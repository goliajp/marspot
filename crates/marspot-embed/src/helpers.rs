//! Helpers: hosted sessions that are not resident, given a task in
//! `helpers/<id>/task.md` and asked to write their result to
//! `result.md` beside it.  The result comes back as an event, never
//! through an inbox: a `HelperState` when the file changes, and one
//! `HelperEnded` with the whole file when the agent's turn ends with a
//! result written, its process exits, its budget runs out, the host
//! stops it, or its parent session ends.  Over the running cap a helper
//! waits in the queue (`helper_queue`).

use std::time::SystemTime;

use crate::error::{CapSource, Error, LimitKind, Refusal};
use crate::helper_queue::Queued;
use crate::helper_types::{EndWhy, HelperFilter, HelperId, HelperInfo, HelperSpec, HelperState, Parent};
use crate::inner::{Inner, Job, Live, Table};
use crate::meta::{HelperMeta, Meta, Reach};
use crate::types::{AccountChoice, Agent, Class, Event, SessionId, SessionName, State};
use crate::Embed;

/// The most of `result.md` an event carries.
const RESULT_MAX: usize = 256 * 1024;
/// The rows of the last screen an ended helper reports.
const SCREEN_ROWS: usize = 20;

/// A helper is `Starting` until its agent comes up: `Working` before
/// that would say an agent is at work while the shell is still taking
/// the launch line.
pub(crate) fn helper_state(live: &Live) -> HelperState {
    match &live.state {
        State::Busy if !live.agent_up => HelperState::Starting,
        State::AwaitingInput => HelperState::AwaitingInput,
        State::AwaitingApproval(p) => HelperState::AwaitingApproval(p.clone()),
        State::Gone => HelperState::Ended,
        _ => HelperState::Working,
    }
}

fn refused(why: Refusal) -> Error {
    Error::Refused { why }
}

impl Embed {
    /// Start a helper, or queue it while the running cap is reached.
    /// Its class is at most its parent's: the host's cap, or the class
    /// of the session it hangs under.  Does file I/O and waits for the
    /// process to come up, as `start` does.
    pub fn helper_start(&self, spec: HelperSpec) -> Result<HelperId, Error> {
        start_helper(&self.inner, spec)
    }

    /// Helpers running, queued and ended (kept 7 days, the newest 256),
    /// in number order; with a tag in `filter`, those with that tag.
    /// Reads the helpers' directories.
    pub fn helpers(&self, filter: &HelperFilter) -> Vec<HelperInfo> {
        let mut out = list(&self.inner, |_| true);
        let known: Vec<HelperId> = out.iter().map(|h| h.id).collect();
        out.extend(crate::helper_runs::all(&self.inner.root).into_iter().filter(|h| !known.contains(&h.id)));
        out.retain(|h| filter.tag.is_none() || h.tag == filter.tag);
        out.sort_by_key(|h| h.id);
        out
    }

    pub fn helper_stop(&self, h: HelperId) -> Result<(), Error> {
        if finish(&self.inner, h.0, EndWhy::Stopped) {
            Ok(())
        } else {
            Err(Error::NotFound { what: "helper", id: h.0.to_string() })
        }
    }
}

/// The class cap a helper under `parent` gets, and where it comes from.
fn cap_of(inner: &Inner, t: &Table, parent: Parent) -> Result<(Class, CapSource), Error> {
    let host_cap = inner.accounts.cap_for(&inner.host);
    match parent {
        Parent::Host => Ok((host_cap, CapSource::HostsToml)),
        Parent::Session(s) => {
            let p = t.sessions.get(&s.0).filter(|l| l.meta.helper.is_none());
            let p = p.ok_or(Error::NotFound { what: "parent session", id: s.0.to_string() })?;
            Ok((p.meta.class.min(host_cap), CapSource::Parent(s)))
        }
    }
}

/// [`Embed::helper_start`], for the host and for its control socket.
/// The checks and the place taken happen under one lock, so two calls
/// at once cannot both take the last place; the files are written
/// outside it, the place held meanwhile.
pub(crate) fn start_helper(inner: &Inner, spec: HelperSpec) -> Result<HelperId, Error> {
    if spec.agent != Agent::Claude {
        return Err(refused(Refusal::Unsupported { agent: spec.agent, op: "a helper" }));
    }
    let spec = HelperSpec { args: crate::launch_args::absolute(&spec.args)?, ..spec };
    crate::launch_args::plan(&spec.args, spec.marspot_mcp && spec.control != crate::types::Control::None)?;
    crate::launch_args::peer_bin().ok_or(refused(Refusal::NoPeer))?;
    let (class, wait) = {
        let mut t = inner.table();
        let (cap, from) = cap_of(inner, &t, spec.parent)?;
        let class = spec.class.unwrap_or(cap);
        if class > cap {
            return Err(refused(Refusal::ClassAboveCap { asked: class, cap, from }));
        }
        if t.held() >= inner.limits.sessions {
            return Err(refused(Refusal::Limit { which: LimitKind::Sessions, cap: inner.limits.sessions }));
        }
        let wait = t.helpers_running() >= inner.limits.helpers_running;
        if wait && t.queued_held() >= inner.limits.helpers_queued {
            return Err(refused(Refusal::Limit { which: LimitKind::Queue, cap: inner.limits.helpers_queued }));
        }
        t.reserve(wait);
        (class, wait)
    };
    let prepared = prepare(inner, spec, class, wait);
    let mut t = inner.table();
    t.unreserve(wait);
    let q = prepared?;
    let id = q.meta.id.0;
    if wait {
        crate::helper_queue::push(inner, &mut t, q);
        return Ok(HelperId(id));
    }
    t.starting.push((q.meta.name.clone(), true));
    drop(t);
    crate::helper_queue::launch(inner, q)?;
    Ok(HelperId(id))
}

/// The helper's number, its files and, when it is to wait, its record:
/// the I/O of a start, done while its place is held.
fn prepare(inner: &Inner, spec: HelperSpec, class: Class, wait: bool) -> Result<Queued, Error> {
    let id = crate::root::allocate_id(&inner.root)?;
    let prompt = write_task(inner, id, &spec.task).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(inner.root.helper_dir(id));
    })?;
    let meta = Meta {
        id: SessionId(id),
        name: SessionName::new(&format!("h{id}"))?,
        agent: spec.agent,
        model: Some(spec.model),
        // a queued helper's record keeps the account it was asked for
        profile: if let AccountChoice::Profile(n) = spec.account { Some(n) } else { None },
        named_account: spec.account != AccountChoice::Auto,
        config_dir: Default::default(),
        cwd: spec.cwd,
        args: spec.args,
        class,
        resident: false,
        conversation: spec.resume.unwrap_or_else(marspot_peer::rand::uuid_v4),
        started_at: SystemTime::now(),
        helper: Some(HelperMeta { parent: spec.parent, tag: spec.tag, budget: spec.budget }),
        reach: Reach { marspot_mcp: spec.marspot_mcp, inbound: spec.inbound, control: spec.control },
    };
    let q = Queued { meta, account: spec.account, prompt };
    if wait {
        crate::helper_queue::record(inner, &q).inspect_err(|_| {
            let _ = std::fs::remove_dir_all(inner.root.helper_dir(id));
        })?;
    }
    Ok(q)
}

/// `task.md` and an empty `result.md`; the first message that points
/// the agent at them.
fn write_task(inner: &Inner, id: u64, task: &str) -> std::io::Result<String> {
    let dir = inner.root.helper_dir(id);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("task.md"), task)?;
    std::fs::write(dir.join("result.md"), "")?;
    Ok(prompt_for(inner, id))
}

pub(crate) fn prompt_for(inner: &Inner, id: u64) -> String {
    let dir = inner.root.helper_dir(id);
    format!("Read the task in {} and write your result to {}.", dir.join("task.md").display(), dir.join("result.md").display())
}

/// The helpers running and queued whose parent `keep` accepts.
pub(crate) fn list(inner: &Inner, keep: impl Fn(Parent) -> bool) -> Vec<HelperInfo> {
    let t = inner.table();
    let info = |m: &Meta, state: HelperState| {
        let h = m.helper.as_ref()?;
        keep(h.parent).then(|| HelperInfo {
            id: HelperId(m.id.0),
            parent: h.parent,
            agent: m.agent,
            model: m.model.clone(),
            account: m.profile,
            state,
            started_at: m.started_at,
            first_line: None,
            tag: h.tag.clone(),
            ended: None,
            result: crate::helper_runs::result_path(&inner.root.helper_dir(m.id.0)),
        })
    };
    let running = t.sessions.values().filter_map(|l| info(&l.meta, helper_state(l)));
    running.chain(t.queued.iter().filter_map(|q| info(&q.meta, HelperState::Queued))).collect()
}

/// Report what changed in each helper's `result.md`, and queue the end
/// of each whose agent waits for input with a result written and no
/// message pending, or whose budget ran out.  `said`: what
/// [`crate::said::read`] found of the messages pending.
pub(crate) fn look(inner: &Inner, t: &mut Table, said: Vec<(u64, u64, crate::said::Scan)>) {
    for (id, from, scan) in said {
        if let Some(live) = t.sessions.get_mut(&id) {
            live.said.apply(from, &scan);
        }
    }
    let now = SystemTime::now();
    for (&id, live) in t.sessions.iter_mut() {
        let Some(h) = &live.meta.helper else { continue };
        if live.pid == 0 {
            continue;
        }
        let len = std::fs::metadata(inner.root.helper_dir(id).join("result.md")).map_or(0, |m| m.len());
        if len != live.result_len {
            live.result_len = len;
            let state = helper_state(live);
            inner.emit(Event::HelperState { h: HelperId(id), state, tag: h.tag.clone() });
        }
        // a turn that ends with the result written is the end only when
        // no message handed to the helper still waits in its inbox
        if len > 0 && live.state == State::AwaitingInput && live.said.pending.is_empty() {
            live.ending = true;
            inner.queue(Job::EndHelper(id, EndWhy::Done));
        } else if deadline(&live.meta).is_some_and(|d| d <= now) {
            live.ending = true;
            inner.queue(Job::EndHelper(id, EndWhy::Budget));
        }
    }
}

/// When a helper's budget runs out.
pub(crate) fn deadline(m: &Meta) -> Option<SystemTime> {
    Some(m.started_at + m.helper.as_ref()?.budget?)
}

/// End helper `id` for `why`, running or queued: its result and last
/// screen are taken first, then its process is hung up and its records
/// removed.  False when no such helper is known, or when it is ended
/// as done while a message handed to it is not yet taken.
pub(crate) fn finish(inner: &Inner, id: u64, why: EndWhy) -> bool {
    let taken = {
        let mut t = inner.table();
        match t.sessions.get_mut(&id) {
            // a `say` handed over after this end was queued is not
            // taken yet: the helper is not done
            Some(l) if l.meta.helper.is_some() && why == EndWhy::Done && !l.said.pending.is_empty() => {
                l.ending = false;
                None
            }
            Some(l) if l.meta.helper.is_some() => t.sessions.remove(&id).map(Ok),
            Some(_) => None,
            None => crate::helper_queue::take(&mut t, id).map(Err),
        }
    };
    let Some(taken) = taken else { return false };
    let (meta, last_screen) = match taken {
        Ok(live) => {
            let screen = last_screen(inner, id);
            crate::l3::hang_up(live.pid, live.child);
            (live.meta, screen)
        }
        Err(q) => (q.meta, String::new()),
    };
    ended(inner, &meta, why, last_screen);
    inner.queue(Job::StartQueued);
    true
}

/// What every way a helper ends shares: the fact logged, the records
/// gone, the end stamped on its directory, and one `HelperEnded`.
pub(crate) fn ended(inner: &Inner, meta: &Meta, why: EndWhy, last_screen: String) {
    let id = meta.id.0;
    let result = read_result(inner, id);
    let _ = crate::root::log_fact(&inner.root, &format!("helper-end\t{id}\t{why:?}"));
    // the process's entry goes with the records: its pid is read first
    let l3 = crate::l3::read_entry(&inner.root, id).map_or(0, |e| e.pid);
    crate::l3::forget(&inner.root, id);
    inner.release(SessionId(id), l3);
    crate::helper_runs::write(&inner.root, meta, &why);
    crate::helper_dirs::stamp_ended(&inner.root, id);
    crate::helper_dirs::sweep(&inner.root, SystemTime::now());
    let tag = meta.helper.as_ref().and_then(|h| h.tag.clone());
    inner.emit(Event::HelperEnded { h: HelperId(id), why, result, last_screen, tag });
}

/// The helpers under session `s`, ended with it.
pub(crate) fn end_children(inner: &Inner, s: SessionId) {
    for h in list(inner, |p| p == Parent::Session(s)) {
        finish(inner, h.id.0, EndWhy::ParentEnded);
    }
}

pub(crate) fn read_result(inner: &Inner, id: u64) -> Option<String> {
    let bytes = std::fs::read(inner.root.helper_dir(id).join("result.md")).ok().filter(|b| !b.is_empty())?;
    if bytes.len() <= RESULT_MAX {
        return Some(String::from_utf8_lossy(&bytes).into_owned());
    }
    let mut s = String::from_utf8_lossy(&bytes[..RESULT_MAX]).into_owned();
    s.push_str(&format!("\n[cut at {RESULT_MAX} bytes of {}]", bytes.len()));
    Some(s)
}

/// The last rows of the helper's screen with something on them.
pub(crate) fn last_screen(inner: &Inner, id: u64) -> String {
    let regions = crate::l3::regions(&inner.root, id);
    let Ok(Some(f)) = marspot_term::grid_shm::peek_frame(&regions) else { return String::new() };
    let cols = usize::from(f.cols.max(1));
    let rows: Vec<String> = f
        .cells
        .chunks(cols)
        .map(|r| r.iter().map(|c| if c.ch == '\0' { ' ' } else { c.ch }).collect::<String>().trim_end().to_string())
        .collect();
    let end = rows.iter().rposition(|r| !r.is_empty()).map_or(0, |i| i + 1);
    rows[end.saturating_sub(SCREEN_ROWS)..end].join("\n")
}
