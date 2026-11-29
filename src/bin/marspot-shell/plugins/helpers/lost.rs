//! Helpers an agent started that went without a word: marspot or the
//! machine restarted and the helper did not come back, or its parent
//! pane had no agent for ten minutes and it was closed.  The loss is a
//! fact in the log (`lost`), so the restart that caused it does not
//! forget it; the notice goes to the parent like any other, waits for
//! an agent there with no try counted, and once it went, or was given
//! up, `lost_told` says so and it is not sent again.  The helper's
//! directory stays until then: the notice carries its result.

use std::path::PathBuf;
use std::sync::Arc;

use marspot_peer::control::AgentKind;

use super::pending::Notice;
use super::table::{Event, Helper};
use super::work::send;
use super::{Shared, notify, records};
use crate::pane_control::names::full_name_or_entry as full_name;
use crate::plugins::claudecode::with_helpers::NOTICE_HEAD;

/// Losses kept untold at once; past it the oldest goes.
pub(super) const CAP: usize = 32;
/// How long a loss waits for an agent in its parent pane.
pub(super) const KEEP_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Why {
    /// The machine started after the helper did.
    MachineRestart,
    /// Its session ended while no shell of marspot ran.
    SessionEnded,
    /// Its parent pane had no agent for ten minutes.
    NoAgent,
}

impl Why {
    pub fn as_str(self) -> &'static str {
        match self {
            Why::MachineRestart => "machine_restart",
            Why::SessionEnded => "session_ended",
            Why::NoAgent => "no_agent",
        }
    }

    pub fn parse(s: &str) -> Option<Why> {
        [Why::MachineRestart, Why::SessionEnded, Why::NoAgent].into_iter().find(|w| w.as_str() == s)
    }
}

/// What a notice of a lost helper says, kept from when it was lost: by
/// the time it goes the helper is out of the table.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Lost {
    pub parent: u64,
    pub name: String,
    pub agent: AgentKind,
    pub title: String,
    pub result: PathBuf,
    /// The digest of the result a delivered notice last carried; empty:
    /// none did.
    pub told_sha: String,
    pub why: Why,
    /// When it went, as near as is known (ms after the epoch).
    pub lost_ms: u64,
    /// When marspot saw it (ms after the epoch).
    pub noted_ms: u64,
}

impl Lost {
    pub fn kv(&self) -> Vec<(&'static str, String)> {
        vec![
            ("parent", self.parent.to_string()),
            ("name", self.name.clone()),
            ("agent", self.agent.as_str().into()),
            ("title", self.title.clone()),
            ("result", self.result.display().to_string()),
            ("told_sha", self.told_sha.clone()),
            ("why", self.why.as_str().into()),
            ("lost_ms", self.lost_ms.to_string()),
            ("noted_ms", self.noted_ms.to_string()),
        ]
    }

    pub fn of(get: &dyn Fn(&str) -> Option<String>) -> Option<Lost> {
        Some(Lost {
            parent: get("parent")?.parse().ok()?,
            name: get("name")?,
            agent: AgentKind::parse(&get("agent")?)?,
            title: get("title").unwrap_or_default(),
            result: PathBuf::from(get("result")?),
            told_sha: get("told_sha").unwrap_or_default(),
            why: Why::parse(&get("why")?)?,
            lost_ms: get("lost_ms")?.parse().ok()?,
            noted_ms: get("noted_ms")?.parse().ok()?,
        })
    }
}

/// When the machine last started (ms after the epoch).
pub(super) fn boot_ms() -> Option<u64> {
    let mut tv = libc::timeval { tv_sec: 0, tv_usec: 0 };
    let mut len = std::mem::size_of::<libc::timeval>();
    let mut mib = [libc::CTL_KERN, libc::KERN_BOOTTIME];
    let ptr = (&raw mut tv).cast::<libc::c_void>();
    let r = unsafe { libc::sysctl(mib.as_mut_ptr(), 2, ptr, &mut len, std::ptr::null_mut(), 0) };
    (r == 0 && tv.tv_sec > 0).then(|| tv.tv_sec as u64 * 1000 + tv.tv_usec as u64 / 1000)
}

/// Why `h`, gone at a start of the shell at `now_ms`, went: a machine
/// that started after it did took it.
pub(super) fn at_start(h: &Helper, boot_ms: Option<u64>, now_ms: u64) -> (Why, u64) {
    match boot_ms.filter(|b| *b > h.started_ms) {
        Some(b) => (Why::MachineRestart, b),
        None => (Why::SessionEnded, now_ms),
    }
}

/// Write down that `h` was lost for `why` at `lost_ms`, under the name
/// it had; only a helper an agent started has someone to tell.
pub(super) fn note(s: &Shared, h: &Helper, name: String, why: Why, lost_ms: u64) {
    if !h.started.agent_caller() {
        return;
    }
    let l = Lost { parent: h.started.parent, name, agent: h.started.agent, title: h.started.title.clone(), result: s.result_path(h.sid), told_sha: h.result_sha.clone(), why, lost_ms, noted_ms: records::now_ms() };
    s.record(h.sid, Event::Lost(Box::new(l)));
}

/// Close helper `sid`, whose parent pane has had no agent, and tell the
/// parent once it has one.  Its name is taken before its pane goes.  A
/// pane still there after the close stays a helper, nothing is told,
/// and the close comes back as this job.
pub(super) fn lose(s: &Arc<Shared>, sid: u64) {
    let Some(h) = s.table().map.get(&sid).cloned() else { return };
    let name = full_name(sid, &crate::observe::shared().fresh(crate::observe::INTERVAL));
    s.lock().losing.insert(sid);
    if !super::close::close(s, sid) {
        return;
    }
    note(s, &h, name, Why::NoAgent, records::now_ms());
    tell(s, sid);
}

/// Send the notice of lost helper `sid`, unless one waits already.  An
/// ordinary notice of it held for its parent is replaced: this one
/// carries its result.
pub(super) fn tell(s: &Arc<Shared>, sid: u64) {
    let Some(l) = s.table().lost.get(&sid).cloned() else { return };
    if s.lock().undelivered.get(sid).is_some_and(|n| n.keep_until.is_some()) {
        return;
    }
    let result = notify::read_result(&l.result);
    let body = text(&l, result.as_deref());
    send(s, sid, Notice { parent: l.parent, body, keep_until: Some(l.noted_ms + KEEP_MS), ..Notice::default() });
}

/// The notice of lost helper `sid` went, or will not: written down,
/// and its directory may go; losses past their time go with it.
pub(super) fn done(s: &Shared, sid: u64, how: &str) {
    told(s, sid, how);
    expire(s, records::now_ms());
}

/// A notice of helper `sid` was delivered; `loss`: the one of its loss.
pub(super) fn delivered(s: &Shared, sid: u64, loss: bool) {
    if loss {
        done(s, sid, "delivered");
    } else {
        expire(s, records::now_ms());
    }
}

fn told(s: &Shared, sid: u64, how: &str) {
    if s.table().lost.contains_key(&sid) {
        marspot::lx_info!("helpers.lost_told", &format!("sid={sid} {how}"));
        s.record(sid, Event::LostTold { how: how.to_string() });
        s.sweep_dirs();
    }
}

/// Losses written longer ago than [`KEEP_MS`] at `now_ms` are not told,
/// and a notice of one still held goes.  Run at a start and wherever a
/// notice is delivered or given up: no clock of its own.
pub(super) fn expire(s: &Shared, now_ms: u64) {
    let old: Vec<u64> = s.table().lost.iter().filter(|(_, l)| l.noted_ms + KEEP_MS <= now_ms).map(|(sid, _)| *sid).collect();
    for sid in old {
        s.lock().undelivered.superseded(sid);
        told(s, sid, "expired");
    }
}

fn when(ms: u64) -> String {
    crate::plugins::usage::iso_utc((ms / 1000) as i64)
}

/// The message to the parent of lost helper `l`, with `result`: what its
/// result file held.
pub(super) fn text(l: &Lost, result: Option<&str>) -> String {
    let name = notify::shown(&l.name);
    let titled = if l.title.is_empty() { String::new() } else { format!(", \"{}\"", notify::shown(&l.title)) };
    let what = match l.why {
        Why::MachineRestart => format!("is gone: the machine restarted at {}, and a helper does not come back from that.", when(l.lost_ms)),
        Why::SessionEnded => format!("is gone: its session ended while marspot was not running (seen when marspot started again at {}).", when(l.lost_ms)),
        Why::NoAgent => format!("was closed at {}: your pane had had no agent for 10 minutes.", when(l.lost_ms)),
    };
    let mut out = format!("{NOTICE_HEAD} Helper \"{name}\" ({}{titled}) {what}\n", l.agent.as_str());
    let path = l.result.display();
    match result {
        // a result that reached the parent is not pasted again
        Some(r) if !l.told_sha.is_empty() && notify::sha(r) == l.told_sha => {
            out.push_str(&format!("Its result reached you before and is unchanged; it is in {path}.\n"));
        }
        Some(r) => {
            out.push_str(&format!("Its result file ({path}) as it was left:\n"));
            out.push_str(&marspot_peer::control::screen::wrap_result(&name, r));
            out.push('\n');
        }
        None => out.push_str(&format!("It had written no result ({path}).\n")),
    }
    out.push_str("Its pane is closed. To go on, start a new helper with HelperStart (resume: \"last\" continues the agent's last conversation in that directory).\n");
    out.push_str(marspot_peer::notice::TRAILER);
    out
}

/// Whether the parent pane of a lost helper is closed: its session's
/// directory is gone.  Its entry alone says nothing, as a core that
/// brings a session back after a restart removes it first.
pub(super) fn parent_closed(parent: u64) -> bool {
    !marspot_term::session_registry::session_dir(parent).exists()
}
