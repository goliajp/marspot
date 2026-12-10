//! Keeping a kimi pane's permission mode on the starts marspot makes:
//! which accounts a pane can move to without a wider mode, and the
//! cold restore and the kept pane's start, which are kept the way a
//! move is (`mode.rs`) or not made.

use std::collections::HashMap;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::Arc;

use marspot_proc::ProcId;

use super::mode::{self, Recorded};
use super::pane::{with_carry, Carry};
use super::PaneKimi;
use crate::plugins::{handoff, pty_op, LogLevel, PluginHost};

/// Why a pane is not moved to an account it could otherwise go to.
pub(super) const HOLD: &str = "the pane's mode cannot be kept there";

/// What identifies a `config.toml` as read: none when it is missing or
/// cannot be looked at.
type Stamp = Option<(i64, i64, u64, u64)>;

fn stamp(file: &Path) -> Stamp {
    std::fs::metadata(file).ok().map(|m| (m.mtime(), m.mtime_nsec(), m.len(), m.ino()))
}

struct Memo {
    proc: ProcId,
    session: Option<String>,
    config: Stamp,
    verdict: Result<(), String>,
}

/// Whether each pane's mode can be kept on each account, remembered
/// until the pane's kimi or its session, or the account's
/// `config.toml`, changes: the answer reads the session's whole record.
#[derive(Default)]
pub(super) struct Keeps {
    memo: HashMap<(u64, u8), Memo>,
}

impl Keeps {
    /// Err(why) when pane `sid`'s kimi would start on account `to`,
    /// under `to_home`, in a mode asking less than it is in.  Said in
    /// the log once per answer.
    pub(super) fn check(&mut self, host: &dyn PluginHost, sid: u64, pane: &PaneKimi, (to, to_home): (u8, &Path)) -> Result<(), String> {
        let config = stamp(&to_home.join("config.toml"));
        if let Some(m) = self.memo.get(&(sid, to)).filter(|m| m.proc == pane.proc && m.session == pane.session && m.config == config) {
            return m.verdict.clone();
        }
        let verdict = source_of(pane).and_then(|source| mode::flags(source, mode::there(to_home, handoff::kimi_resume(sid, to_home).as_deref())).map(|_| ()));
        if let Err(why) = &verdict {
            host.log(LogLevel::Info, "quota.mode_kept", &format!("sid={sid}: not moved to profile {to}: {why}"));
        }
        self.memo.insert((sid, to), Memo { proc: pane.proc, session: pane.session.clone(), config, verdict: verdict.clone() });
        verdict
    }

    pub(super) fn retain(&mut self, live: impl Fn(u64) -> bool) {
        self.memo.retain(|(sid, _), _| live(*sid));
    }
}

/// The mode of the session pane's kimi runs.
pub(super) fn source_of(pane: &PaneKimi) -> Result<Recorded, String> {
    pane.session
        .as_deref()
        .and_then(|id| super::session::wire_of(&pane.home, id))
        .and_then(|w| mode::recorded(&w))
        .ok_or_else(|| "this session's record cannot be read, so its permission mode is not known".to_string())
}

/// What a kimi marspot starts again keeps the mode of.
pub(crate) enum Restart<'a> {
    /// Session `id` under `home`, resumed.
    Session { home: &'a Path, id: &'a str },
    /// The kimi pane `sid` last ran, as its cold-restore row says; a
    /// pane with none is taken to be in manual, which asks most.
    Pane(u64),
}

/// Run `f` with every kimi it starts kept in the mode `from` names, or
/// started not at all: None and the reason when it cannot be kept.
pub(crate) fn restart<T>(from: Restart, f: impl FnOnce() -> Option<T>) -> Result<T, String> {
    let source = match from {
        Restart::Session { home, id } => super::session::wire_of(home, id)
            .and_then(|w| mode::recorded(&w))
            .ok_or_else(|| "the session's record cannot be read, so its permission mode is not known".to_string())?,
        Restart::Pane(sid) => last_mode(sid).unwrap_or_default(),
    };
    match with_carry(Carry { alias: None, mode: Some(source) }, f) {
        (_, Some(why)) => Err(why),
        (Some(out), None) => Ok(out),
        (None, None) => Err("the line cannot be built".to_string()),
    }
}

/// The mode of the session pane `sid`'s kimi last ran.
fn last_mode(sid: u64) -> Option<Recorded> {
    let file = marspot::paths::state_root().join("plugins").join("kimi").join(crate::plugins::cold_resume::FILE);
    let rows = crate::plugins::cold_resume::decode(&std::fs::read_to_string(file).ok()?);
    let row = rows.into_iter().find(|r| r.sid == sid)?;
    mode::recorded(&super::session::wire_of(Path::new(&row.home), &row.session)?)
}

/// An op that fails at once with `why`, before anything is stopped or
/// typed, so `card` (its steps left to this) shows the reason over the
/// pane, at the start of `target`.
pub(crate) fn refused_op(name: &'static str, card: pty_op::card::Card, target: &str, why: String) -> pty_op::PtyOp {
    use marspot::shell_proto::BusyStepKind;
    let card = card.step(pty_op::card::CardStep::with(BusyStepKind::StartAgent, target, "keep_mode"));
    let fail: pty_op::CallFn = Arc::new(move || Err(why.clone()));
    pty_op::PtyOp::new(name).card(card).step(pty_op::Step::call(fail).named("keep_mode"))
}

#[cfg(test)]
#[path = "keep_tests.rs"]
mod tests;
