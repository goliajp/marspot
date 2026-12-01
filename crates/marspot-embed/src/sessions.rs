//! Starting, listing, talking to and ending hosted sessions.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime};

use marspot_peer::frame::{Priority, user_line};

use crate::accounts::PickSpec;
use crate::error::{CapSource, Error, LimitKind, Refusal};
use crate::inner::{Inner, Live};
use crate::meta::Meta;
use crate::types::{AccountChoice, Agent, Event, SessionId, SessionInfo, SessionSpec, State, Ticket, When};
use crate::Embed;

/// The most one `say` carries.
pub(crate) const SAY_MAX_BYTES: usize = 256 * 1024;

fn refused(why: Refusal) -> Error {
    Error::Refused { why }
}

impl Embed {
    /// Start a session: its own process, its agent launched in it under
    /// the account picked for it.  Refused, before anything starts, for
    /// a class above the host's cap, a flag off the allowlist, a name in
    /// use or a full table.  Does file I/O and waits up to seconds for
    /// the process to come up; not for a latency-sensitive thread.
    pub fn start(&self, spec: SessionSpec) -> Result<SessionId, Error> {
        let inner = &self.inner;
        let args = crate::claude::allowed_args(&spec.args)?;
        let cap = inner.accounts.cap_for(&inner.host);
        if spec.class > cap {
            return Err(refused(Refusal::ClassAboveCap { asked: spec.class, cap, from: CapSource::HostsToml }));
        }
        {
            let t = inner.table();
            if t.sessions.len() as u32 >= inner.limits.sessions {
                return Err(refused(Refusal::Limit { which: LimitKind::Sessions, cap: inner.limits.sessions }));
            }
            if crate::meta::all(&inner.root).iter().any(|m| m.name == spec.name) {
                return Err(refused(Refusal::NameTaken { name: spec.name.as_str().to_string() }));
            }
        }
        let id = SessionId(crate::root::allocate_id(&inner.root)?);
        let meta = Meta {
            id,
            name: spec.name,
            agent: spec.agent,
            model: spec.model,
            profile: None,
            config_dir: Default::default(),
            cwd: spec.cwd,
            args,
            class: spec.class,
            resident: spec.resident,
            conversation: marspot_peer::rand::uuid_v4(),
            started_at: SystemTime::now(),
            helper: None,
        };
        begin(&self.inner, meta, spec.account, None)?;
        Ok(id)
    }

    pub fn sessions(&self) -> Vec<SessionInfo> {
        self.inner
            .table()
            .sessions
            .values()
            .filter(|l| l.meta.helper.is_none())
            .map(|l| {
                let transcript = crate::claude::transcript(&l.meta);
                SessionInfo {
                    id: l.meta.id,
                    name: l.meta.name.clone(),
                    agent: l.meta.agent,
                    model: l.meta.model.clone(),
                    account: l.meta.profile,
                    class: l.meta.class,
                    state: l.state.clone(),
                    resident: l.meta.resident,
                    conversation: Some(l.meta.conversation.clone()),
                    cwd: l.meta.cwd.clone(),
                    started_at: l.meta.started_at,
                    transcript: transcript.exists().then_some(transcript),
                }
            })
            .collect()
    }

    /// Hand `text` to the session's agent through its own inbox, never
    /// by typing.  `tag` comes back on the state changes that follow.
    /// Refused over 256 KiB, or with the session's backlog full.
    pub fn say(&self, s: SessionId, text: &str, when: When, tag: Option<String>) -> Result<Ticket, Error> {
        let inner = &self.inner;
        if text.len() > SAY_MAX_BYTES {
            return Err(refused(Refusal::Limit { which: LimitKind::MessageBytes, cap: SAY_MAX_BYTES as u32 }));
        }
        let not_found = || Error::NotFound { what: "agent inbox of session", id: s.0.to_string() };
        // the backlog slot is taken under the lock and the inbox written
        // outside it: a slow inbox must not hold up the watch thread
        let meta = {
            let mut t = inner.table();
            let live = t.sessions.get_mut(&s.0).filter(|l| l.pid != 0).ok_or(Error::NotFound { what: "session", id: s.0.to_string() })?;
            if live.meta.agent != Agent::Claude {
                return Err(refused(Refusal::Unsupported { agent: live.meta.agent, op: "say" }));
            }
            if when == When::IfIdle && live.state != State::AwaitingInput {
                return Err(refused(Refusal::NotIdle { s }));
            }
            if live.backlog >= inner.limits.say_backlog {
                return Err(refused(Refusal::Limit { which: LimitKind::SayBacklog, cap: inner.limits.say_backlog }));
            }
            live.backlog += 1;
            live.meta.clone()
        };
        let sent = deliver(inner, &meta, text, when);
        let mut t = inner.table();
        let live = t.sessions.get_mut(&s.0);
        match sent {
            Ok(n) => {
                if let Some(live) = live {
                    live.tag = tag;
                }
                Ok(Ticket(n))
            }
            Err(e) => {
                if let Some(live) = live {
                    live.backlog = live.backlog.saturating_sub(1);
                }
                Err(e.unwrap_or_else(not_found))
            }
        }
    }

    /// End the session: its process is hung up (its agent with it) and
    /// waited for, and its records removed.
    pub fn end(&self, s: SessionId) -> Result<(), Error> {
        let inner = &self.inner;
        let live = inner.table().sessions.remove(&s.0).ok_or(Error::NotFound { what: "session", id: s.0.to_string() })?;
        crate::root::log_fact(&inner.root, &format!("end\t{}", s.0))?;
        hang_up(live.pid, live.child);
        let _ = std::fs::remove_file(inner.root.record(s.0));
        crate::l3::regions(&inner.root, s.0).delete();
        inner.accounts.release(s);
        inner.emit(Event::SessionState { s, state: State::Gone, tag: live.tag });
        crate::helpers::end_children(inner, s);
        Ok(())
    }
}

/// One line into the inbox of `meta`'s agent, the fact logged first;
/// `Err(None)`: the agent has no inbox now.
fn deliver(inner: &Inner, meta: &Meta, text: &str, when: When) -> Result<u64, Option<Error>> {
    let socket = crate::claude::record(meta).and_then(|r| r.socket).ok_or(None)?;
    let n = inner.tickets.fetch_add(1, Ordering::Relaxed) + 1;
    let priority = if when == When::Now { Priority::Now } else { Priority::Next };
    let from = inner.host.as_str().to_string();
    let line = user_line(text, &from, priority, &format!("embed-{}-{n}", std::process::id()));
    crate::root::log_fact(&inner.root, &format!("say\t{}\t{n}", meta.id.0)).map_err(|e| Some(e.into()))?;
    marspot_peer::inbox::write_in(&[crate::claude::registry_dir(meta)], &socket, &line)
        .map_err(|e| Some(Error::Io(std::io::Error::other(e))))?;
    Ok(n)
}

/// Place `meta`'s session on an account, record it, and launch it,
/// its agent given `prompt` as its first message.  Nothing is left
/// behind when it fails.
pub(crate) fn begin(inner: &Inner, mut meta: Meta, account: AccountChoice, prompt: Option<&str>) -> Result<(), Error> {
    let id = meta.id;
    let lease = inner.accounts.pick_account(&PickSpec {
        host: &inner.host,
        agent: meta.agent,
        model: meta.model.as_deref(),
        class: meta.class,
        account,
        session: id,
        holder_pid: std::process::id() as i32,
    })?;
    meta.profile = lease.profile;
    meta.config_dir = lease.config_dir;
    meta.write(&inner.root)?;
    crate::root::log_fact(&inner.root, &format!("start\t{}\t{}\t{}", id.0, meta.name.as_str(), meta.conversation))?;
    launch(inner, meta, prompt).inspect_err(|_| {
        let _ = std::fs::remove_file(inner.root.record(id.0));
        inner.accounts.release(id);
    })
}

fn launch(inner: &Inner, meta: Meta, prompt: Option<&str>) -> Result<(), Error> {
    let id = meta.id.0;
    let spawned = crate::l3::spawn(&inner.root, &inner.bin, id, &meta.cwd)?;
    crate::l3::wait_drawn(&inner.root, id, Duration::from_secs(5));
    let line = crate::claude::launch_line(&meta, false, &crate::control_path(&inner.root), prompt);
    crate::l3::type_bytes(&spawned.control, id, line.as_bytes())?;
    let mut live = Live::new(meta, spawned.entry.pid, Some(spawned.child), spawned.control, spawned.entry.build);
    let mut t = inner.table();
    live.asked_image = t.image;
    inner.arm(&mut live);
    inner.state_event(SessionId(id), &live);
    t.sessions.insert(id, live);
    drop(t);
    inner.kq.wake();
    Ok(())
}

/// SIGHUP, the signal that closes a session for good, and wait for the
/// process to go.
pub(crate) fn hang_up(pid: i32, child: Option<std::process::Child>) {
    if pid <= 1 {
        return;
    }
    // SAFETY: a signal to the session process this host started or attached.
    unsafe { marspot_sys::kill(pid, marspot_sys::SIGHUP) };
    if let Some(mut c) = child {
        let _ = c.wait();
        return;
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    // SAFETY: signal 0 only asks whether the pid exists.
    while unsafe { marspot_sys::kill(pid, 0) } == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
}
