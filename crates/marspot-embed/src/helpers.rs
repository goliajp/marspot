//! Helpers: hosted sessions that are not resident, given a task in
//! `helpers/<id>/task.md` and asked to write their result to
//! `result.md` beside it.  The result comes back as an event, never
//! through an inbox: a `HelperState` when the file changes, and one
//! `HelperEnded` with the whole file when the agent's turn ends with a
//! result written, its process exits, the host stops it, or its parent
//! session ends.

use std::time::SystemTime;

use crate::error::{CapSource, Error, LimitKind, Refusal};
use crate::helper_types::{EndWhy, HelperId, HelperInfo, HelperSpec, HelperState, Parent};
use crate::inner::{Inner, Job, Table};
use crate::meta::{HelperMeta, Meta};
use crate::types::{Agent, Event, SessionId, SessionName, State};
use crate::Embed;

/// The most of `result.md` an event carries.
const RESULT_MAX: usize = 256 * 1024;
/// The rows of the last screen an ended helper reports.
const SCREEN_ROWS: usize = 20;

pub(crate) fn helper_state(s: &State) -> HelperState {
    match s {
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
    /// Start a helper.  Its class is at most its parent's: the host's
    /// cap, or the class of the session it hangs under.  Does file I/O
    /// and waits for the process to come up, as `start` does.
    pub fn helper_start(&self, spec: HelperSpec) -> Result<HelperId, Error> {
        start_helper(&self.inner, spec)
    }

    pub fn helpers(&self) -> Vec<HelperInfo> {
        list(&self.inner)
    }

    pub fn helper_stop(&self, h: HelperId) -> Result<(), Error> {
        if finish(&self.inner, h.0, EndWhy::Stopped) {
            Ok(())
        } else {
            Err(Error::NotFound { what: "helper", id: h.0.to_string() })
        }
    }
}

/// [`Embed::helper_start`], for the host and for its control socket.
pub(crate) fn start_helper(inner: &Inner, spec: HelperSpec) -> Result<HelperId, Error> {
    if spec.agent != Agent::Claude {
        return Err(refused(Refusal::Unsupported { agent: spec.agent, op: "a helper" }));
    }
    let host_cap = inner.accounts.cap_for(&inner.host);
    let (cap, from) = {
        let t = inner.table();
        let running = t.sessions.values().filter(|l| l.meta.helper.is_some()).count() as u32;
        if running >= inner.limits.helpers_running {
            return Err(refused(Refusal::Limit { which: LimitKind::Helpers, cap: inner.limits.helpers_running }));
        }
        match spec.parent {
            Parent::Host => (host_cap, CapSource::HostsToml),
            Parent::Session(s) => {
                let p = t.sessions.get(&s.0).ok_or(Error::NotFound { what: "parent session", id: s.0.to_string() })?;
                (p.meta.class.min(host_cap), CapSource::Parent(s))
            }
        }
    };
    let class = spec.class.unwrap_or(cap);
    if class > cap {
        return Err(refused(Refusal::ClassAboveCap { asked: class, cap, from }));
    }
    let id = crate::root::allocate_id(&inner.root)?;
    let prompt = write_task(inner, id, &spec.task)?;
    let meta = Meta {
        id: SessionId(id),
        name: SessionName::new(&format!("h{id}"))?,
        agent: spec.agent,
        model: Some(spec.model),
        profile: None,
        config_dir: Default::default(),
        cwd: spec.cwd,
        args: Vec::new(),
        class,
        resident: false,
        conversation: spec.resume.unwrap_or_else(marspot_peer::rand::uuid_v4),
        started_at: SystemTime::now(),
        helper: Some(HelperMeta { parent: spec.parent, tag: spec.tag }),
    };
    crate::sessions::begin(inner, meta, spec.account, Some(&prompt))?;
    Ok(HelperId(id))
}

/// `task.md` and an empty `result.md`; the first message that points
/// the agent at them.
fn write_task(inner: &Inner, id: u64, task: &str) -> std::io::Result<String> {
    let dir = inner.root.helper_dir(id);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("task.md"), task)?;
    std::fs::write(dir.join("result.md"), "")?;
    Ok(format!(
        "Read the task in {} and write your result to {}.",
        dir.join("task.md").display(),
        dir.join("result.md").display()
    ))
}

pub(crate) fn list(inner: &Inner) -> Vec<HelperInfo> {
    let t = inner.table();
    t.sessions
        .values()
        .filter_map(|l| {
            let h = l.meta.helper.as_ref()?;
            Some(HelperInfo {
                id: HelperId(l.meta.id.0),
                parent: h.parent,
                agent: l.meta.agent,
                model: l.meta.model.clone(),
                account: l.meta.profile,
                state: helper_state(&l.state),
                started_at: l.meta.started_at,
                first_line: None,
            })
        })
        .collect()
}

/// Report what changed in each helper's `result.md`, and queue the end
/// of each whose agent waits for input with a result written.
pub(crate) fn look(inner: &Inner, t: &mut Table) {
    for (&id, live) in t.sessions.iter_mut() {
        let Some(h) = &live.meta.helper else { continue };
        if live.pid == 0 {
            continue;
        }
        let len = std::fs::metadata(inner.root.helper_dir(id).join("result.md")).map_or(0, |m| m.len());
        if len != live.result_len {
            live.result_len = len;
            let state = helper_state(&live.state);
            inner.emit(Event::HelperState { h: HelperId(id), state, tag: h.tag.clone() });
        }
        if len > 0 && live.state == State::AwaitingInput {
            inner.queue(Job::EndHelper(id, EndWhy::Done));
        }
    }
}

/// End helper `id` for `why`: its result and last screen are taken
/// first, then its process is hung up and its records removed.  False
/// when no such helper runs.
pub(crate) fn finish(inner: &Inner, id: u64, why: EndWhy) -> bool {
    let Some(live) = inner.table().sessions.remove(&id) else { return false };
    let Some(h) = live.meta.helper.clone() else {
        inner.table().sessions.insert(id, live);
        return false;
    };
    let result = read_result(inner, id);
    let last_screen = last_screen(inner, id);
    crate::sessions::hang_up(live.pid, live.child);
    let _ = std::fs::remove_file(inner.root.record(id));
    crate::l3::regions(&inner.root, id).delete();
    inner.accounts.release(SessionId(id));
    inner.emit(Event::HelperEnded { h: HelperId(id), why, result, last_screen, tag: h.tag });
    true
}

/// The helpers under session `s`, ended with it.
pub(crate) fn end_children(inner: &Inner, s: SessionId) {
    let ids: Vec<u64> = inner
        .table()
        .sessions
        .iter()
        .filter(|(_, l)| l.meta.helper.as_ref().is_some_and(|h| h.parent == Parent::Session(s)))
        .map(|(&id, _)| id)
        .collect();
    for id in ids {
        finish(inner, id, EndWhy::ParentEnded);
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
fn last_screen(inner: &Inner, id: u64) -> String {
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
