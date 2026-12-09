//! Starting, listing, talking to and ending hosted sessions.

use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

use marspot_peer::frame::{Priority, user_line};

use crate::accounts::PickSpec;
use crate::error::{CapSource, Error, LimitKind, Refusal};
use crate::inner::{Inner, Live};
use crate::meta::{Meta, Reach};
use crate::types::{AccountChoice, Agent, Control, Event, SessionId, SessionInfo, SessionSpec, State, Target, Ticket, When};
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
        let args = crate::launch_args::absolute(&spec.args)?;
        crate::launch_args::plan(&args, spec.marspot_mcp && spec.control != Control::None)?;
        crate::launch_args::peer_bin().ok_or(refused(Refusal::NoPeer))?;
        let cap = inner.accounts.cap_for(&inner.host);
        if spec.class > cap {
            return Err(refused(Refusal::ClassAboveCap { asked: spec.class, cap, from: CapSource::HostsToml }));
        }
        // the place and the name are taken under one lock, so two calls
        // at once cannot both take the last place or the same name
        {
            let mut t = inner.table();
            if t.held() >= inner.limits.sessions {
                return Err(refused(Refusal::Limit { which: LimitKind::Sessions, cap: inner.limits.sessions }));
            }
            let taken = t.starting.iter().any(|(n, _)| *n == spec.name);
            if taken || crate::meta::all(&inner.root).iter().any(|m| m.name == spec.name) {
                return Err(refused(Refusal::NameTaken { name: spec.name.as_str().to_string() }));
            }
            t.starting.push((spec.name.clone(), false));
        }
        let name = spec.name.clone();
        let r = start_held(inner, spec, args);
        inner.table().starting.retain(|(n, _)| *n != name);
        r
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

    /// Hand `text` to the agent of a session or a helper through its
    /// own inbox, never by typing; `When::Next` waits for the turn in
    /// progress to end.  `tag` comes back on a session's state changes
    /// that follow (a helper's events keep the tag of its spec).
    /// Refused over 256 KiB, or with the backlog full.
    pub fn say(&self, to: impl Into<Target>, text: &str, when: When, tag: Option<String>) -> Result<Ticket, Error> {
        let inner = &self.inner;
        if text.len() > SAY_MAX_BYTES {
            return Err(refused(Refusal::Limit { which: LimitKind::MessageBytes, cap: SAY_MAX_BYTES as u32 }));
        }
        let (s, helper, what) = match to.into() {
            Target::Session(s) => (s, false, "session"),
            Target::Helper(h) => (SessionId(h.0), true, "helper"),
        };
        let not_found = || Error::NotFound { what: "agent inbox of session", id: s.0.to_string() };
        // a helper's transcript is looked at before the table is locked:
        // its length is where a scan for this message may start, and a
        // record written after the look cannot name the message either
        let len = if helper { inner.table().sessions.get(&s.0).map(|l| crate::claude::transcript(&l.meta)) } else { None };
        let len = len.map_or(0, |p| std::fs::metadata(p).map_or(0, |m| m.len()));
        // the backlog slot is taken under the lock and the inbox written
        // outside it: a slow inbox must not hold up the watch thread
        let meta = {
            let mut t = inner.table();
            let live = t.sessions.get_mut(&s.0).filter(|l| l.pid != 0 && l.meta.helper.is_some() == helper);
            let live = live.ok_or(Error::NotFound { what, id: s.0.to_string() })?;
            if live.meta.agent != Agent::Claude {
                return Err(refused(Refusal::Unsupported { agent: live.meta.agent, op: "say" }));
            }
            if when == When::IfIdle && live.state != State::AwaitingInput {
                return Err(refused(Refusal::NotIdle { s }));
            }
            // a helper's messages not yet taken are a backlog too: its
            // count of `say()`s is cleared when its agent waits for input
            if live.backlog >= inner.limits.say_backlog || live.said.pending.len() >= inner.limits.say_backlog as usize {
                return Err(refused(Refusal::Limit { which: LimitKind::SayBacklog, cap: inner.limits.say_backlog }));
            }
            live.backlog += 1;
            // set before the write: the state change the message causes
            // may be read before the write returns
            let before = std::mem::replace(&mut live.tag, tag.clone());
            let n = inner.tickets.fetch_add(1, Ordering::Relaxed) + 1;
            // the id Claude writes back on the record that takes the
            // message; the ticket number stays the host's own
            let msg_id = marspot_peer::rand::uuid_v4();
            if helper {
                // pending before the write: the agent may take it at once
                live.said.add(msg_id.clone(), len);
            }
            (live.meta.clone(), before, n, msg_id)
        };
        let (meta, before, n, msg_id) = meta;
        let e = match deliver(inner, &meta, text, when, n, &msg_id) {
            Ok(()) => return Ok(Ticket(n)),
            Err(e) => e,
        };
        let mut released = false;
        if let Some(live) = inner.table().sessions.get_mut(&s.0) {
            live.backlog = live.backlog.saturating_sub(1);
            // a say that came after this one and succeeded keeps its tag
            if live.tag == tag {
                live.tag = before;
            }
            released = helper && live.said.drop_id(&msg_id);
        }
        // the id may have been all that kept a finished helper from its
        // end, and nothing else wakes the watch thread to see it
        if released {
            inner.kq.wake();
        }
        Err(e.unwrap_or_else(not_found))
    }

    /// End the session: its process is hung up (its agent with it) and
    /// waited for, and its records removed.
    pub fn end(&self, s: SessionId) -> Result<(), Error> {
        let inner = &self.inner;
        // a session whose restore is queued or under way is ended too:
        // the restore finds it gone and undoes itself
        let (live, restoring) = {
            let mut t = inner.table();
            (t.sessions.remove(&s.0), t.restoring.remove(&s.0))
        };
        if live.is_none() && !restoring {
            return Err(Error::NotFound { what: "session", id: s.0.to_string() });
        }
        crate::root::log_fact(&inner.root, &format!("end\t{}", s.0))?;
        let l3 = live.as_ref().map_or(0, |l| l.pid);
        let tag = live.and_then(|l| {
            crate::l3::hang_up(l.pid, l.child);
            l.tag
        });
        crate::l3::forget(&inner.root, s.0);
        inner.release(s, l3);
        inner.emit(Event::SessionState { s, state: State::Gone, tag });
        crate::helpers::end_children(inner, s);
        Ok(())
    }
}

/// [`Embed::start`] once its place is held.
fn start_held(inner: &Inner, spec: SessionSpec, args: Vec<String>) -> Result<SessionId, Error> {
    let id = SessionId(crate::root::allocate_id(&inner.root)?);
    let meta = Meta {
        id,
        name: spec.name,
        agent: spec.agent,
        model: spec.model,
        profile: None,
        named_account: false,
        config_dir: Default::default(),
        cwd: spec.cwd,
        args,
        class: spec.class,
        resident: spec.resident,
        conversation: marspot_peer::rand::uuid_v4(),
        started_at: SystemTime::now(),
        helper: None,
        reach: Reach { marspot_mcp: spec.marspot_mcp, inbound: spec.inbound, control: spec.control },
    };
    begin(inner, meta, spec.account, None)?;
    Ok(id)
}

/// One line into the inbox of `meta`'s agent, message `n` with id
/// `msg_id`, the fact logged first; `Err(None)`: the agent has no inbox
/// now.
fn deliver(inner: &Inner, meta: &Meta, text: &str, when: When, n: u64, msg_id: &str) -> Result<(), Option<Error>> {
    let socket = crate::claude::record(meta).and_then(|r| r.socket).ok_or(None)?;
    let priority = if when == When::Now { Priority::Now } else { Priority::Next };
    let from = format!("uds:{}", inner.root.path().join("inbox.sock").display());
    let line = user_line(text, &from, priority, msg_id);
    crate::root::log_fact(&inner.root, &format!("say\t{}\t{n}\t{msg_id}", meta.id.0)).map_err(|e| Some(e.into()))?;
    marspot_peer::inbox::write_in(&[crate::claude::registry_dir(meta)], &socket, &line)
        .map_err(|e| Some(Error::Io(std::io::Error::other(e))))?;
    Ok(())
}

/// Place `meta`'s session on an account, record it, and launch it,
/// its agent given `prompt` as its first message.  Nothing is left
/// behind when it fails.
pub(crate) fn begin(inner: &Inner, mut meta: Meta, account: AccountChoice, prompt: Option<&str>) -> Result<(), Error> {
    let id = meta.id;
    let placed = inner.accounts.pick(&PickSpec { agent: meta.agent, model: meta.model.as_deref(), account, session: id })?;
    meta.profile = Some(placed.profile);
    meta.named_account = account != AccountChoice::Auto;
    meta.config_dir = placed.config_dir.clone();
    let started = meta
        .write(&inner.root)
        .map_err(Error::from)
        .and_then(|()| Ok(crate::root::log_fact(&inner.root, &format!("start\t{}\t{}\t{}", id.0, meta.name.as_str(), meta.conversation))?))
        .and_then(|()| launch(inner, meta, &placed, prompt));
    // a lease already handed to the session's process was given back
    // by `launch`
    started.inspect_err(|_| {
        crate::l3::forget(&inner.root, id.0);
        inner.release(id, 0);
    })
}

/// Start the session's process, hand it the lease, then its agent.
fn launch(inner: &Inner, meta: Meta, placed: &crate::accounts::Placed, prompt: Option<&str>) -> Result<(), Error> {
    let id = meta.id.0;
    let line = launch_line(inner, &meta, false, prompt)?;
    let spawned = crate::l3::spawn(&inner.root, &inner.bin, id, &meta.cwd)?;
    if let Err(e) = inner.accounts.hand_to(placed, spawned.entry.pid) {
        crate::l3::hang_up(spawned.entry.pid, Some(spawned.child));
        return Err(e);
    }
    crate::l3::wait_drawn(&inner.root, id, Duration::from_secs(5));
    if let Err(e) = crate::l3::type_bytes(&spawned.control, id, line.as_bytes()) {
        crate::l3::hang_up(spawned.entry.pid, Some(spawned.child));
        inner.release(meta.id, spawned.entry.pid);
        return Err(e.into());
    }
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

/// The line that starts `meta`'s agent, its settings and MCP files
/// written for this launch.
pub(crate) fn launch_line(inner: &Inner, meta: &Meta, resume: bool, prompt: Option<&str>) -> Result<String, Error> {
    let args = crate::launch_args::launch_args(&inner.root, meta, crate::launch_args::peer_bin().as_deref())?;
    let control = crate::control::path_for(&inner.root, meta.reach.control);
    Ok(crate::claude::launch_line(meta, resume, control.as_deref(), &args, prompt))
}
