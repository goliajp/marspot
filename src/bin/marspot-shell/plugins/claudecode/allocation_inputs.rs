//! What the allocation core is told about Claude, from one scan.
//!
//! Accounts: the week and the Fable cap as the feed reads them, a
//! renewal that has passed read as a fresh window.  An account the feed
//! does not cover, or covers with no week reading, is no target and is
//! left out; one whose Fable cap is listed with no reading is no
//! target for Fable.  Panes: bound ones with a profile of their own,
//! judged as Fable when running it or while the main thread has it
//! marked as needing it.  The marks are the main thread's own, read
//! from the file it keeps them in: the scan worker shares no memory
//! with it.

use marspot_term::id_hash::IdMap;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::SystemTime;

use super::allocation_attrib::{Found, id_of, row_of};
use super::fable_need::{self, MARK_FOR, Marks};
use super::quota::{self, Room};
use super::{BindMeta, CcActivity, ScanResult, SessionInfo, account, rooms};
use crate::plugins::allocation::{Class, FIVE_FULL, FIVE_H, FiveHour, KAPPA_FABLE, Load, Quant};
use marspot_agent::quota::room::FIVE_HOUR_SPENT;
use marspot_agent::sched::reset::{Supply, with_supply};
use marspot_agent::types::account::{Account, Scope, Span, Window};

/// A week with no renewal read is ranked a whole week ahead.
const WEEK_S: i64 = 7 * 86_400;

/// A reading older than this is extrapolated and ranked after fresh ones.
pub(super) const STALE_ACCOUNT_S: i64 = 30 * 60;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct AccountIn {
    pub profile: u8,
    pub week_used: f64,
    /// The Fable cap's reading; `None` when the feed gives none.
    pub fable_used: Option<f64>,
    /// The Fable cap is read, or there is none: not listed with no reading.
    pub fable_known: bool,
    pub week_renews: i64,
    pub fable_renews: i64,
    pub open: bool,
    pub measured_at: i64,
    /// What its stored resets bring back before they end.
    pub supply: Vec<Supply>,
    /// Its five-hour window where the feed reads one: the share used and
    /// when it renews, where known.
    pub five: Option<(f64, Option<i64>)>,
}

impl AccountIn {
    /// The core's view as of `now`, the reading pushed forward by
    /// `rate_since` (weeks an hour) when it is old.
    pub(super) fn quant(&self, now: i64, rate_since: f64) -> Quant {
        with_supply(&self.reading(now, rate_since), &Load { restricted: 0.0, plain: rate_since }, KAPPA_FABLE, &self.supply)
    }

    /// The same with no stored reset counted in.
    pub(super) fn reading(&self, now: i64, rate_since: f64) -> Quant {
        let age = now - self.measured_at;
        let stale = age > STALE_ACCOUNT_S;
        let w = if stale { self.week_used + rate_since * age as f64 / 3600.0 } else { self.week_used };
        let f = if self.fable_known { KAPPA_FABLE * (1.0 - self.fable_used.unwrap_or(0.0)).max(0.0) } else { 0.0 };
        let r = (1.0 - w).max(0.0);
        let hours = |at: i64| (at - now) as f64 / 3600.0;
        Quant { id: self.profile, r, f, t: hours(self.week_renews), tf: hours(self.fable_renews), open: self.open, stale, window_unread: !self.fable_known, five: self.five_hour(now) }
    }

    /// Its five-hour window as of `now`: what is left of the running one
    /// at `FIVE_FULL` a window, spent from the margin the choices read it
    /// spent at; one with no end read renews five hours on, and none
    /// renews later than that, a window's whole length.
    pub(super) fn five_hour(&self, now: i64) -> Option<FiveHour> {
        let (used, renews) = self.five?;
        let left = if used >= FIVE_HOUR_SPENT { 0.0 } else { (1.0 - used).max(0.0) * FIVE_FULL };
        let renews_h = renews.map_or(FIVE_H, |at| ((at - now) as f64 / 3600.0).min(FIVE_H));
        Some(FiveHour { left, renews_h, full: FIVE_FULL })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct PaneIn {
    pub sid: u64,
    /// The account it counts on, as the planner names it (`first_of`).
    pub profile: u8,
    /// The number it is on, which what it is told names.
    pub number: u8,
    pub class: Class,
    /// When the main thread marked it as needing Fable, while marked.
    pub marked_at: Option<i64>,
    /// Its last refusal of any kind, unix seconds.
    pub refused_at: Option<i64>,
    pub resting: bool,
    pub helper: bool,
    /// Its account cannot answer it now.
    pub out: bool,
    pub transcript: Option<PathBuf>,
    /// The session id and working directory it was bound with.
    pub session: Option<String>,
    pub cwd: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Snapshot {
    pub now: i64,
    /// When the feed was written; `None` when there is no feed.
    pub feed_at: Option<i64>,
    pub accounts: Vec<AccountIn>,
    pub panes: Vec<PaneIn>,
    /// Every live pane, bound or not.
    pub live: Vec<u64>,
    /// Panes whose last refusal was of the five-hour window, by sid.
    pub refused_five: Vec<u64>,
}

pub(super) fn snapshot(result: &ScanResult, seen: &HashMap<PathBuf, SessionInfo>, marks: &IdMap<u64, i64>, now: i64) -> Snapshot {
    let Some(usage) = result.usage.as_ref() else {
        return Snapshot { now, live: result.sessions_seen.clone(), ..Snapshot::default() };
    };
    let email = |p: u8| result.profiles.iter().find(|(n, _)| *n == p).and_then(|(_, e)| e.clone());
    let accounts = accounts_of(&result.profiles, &super::profiles::login_ids(), usage, now);
    let rooms: Vec<(u8, Room)> = rooms::rooms_for(&result.profiles.iter().map(|(n, _)| *n).collect::<Vec<_>>(), &usage.accounts, email, now);
    let mut panes: Vec<PaneIn> = result.new_meta.iter().filter_map(|(sid, m)| pane_in(*sid, m, result, seen, marks, &rooms, now)).collect();
    panes.iter_mut().for_each(|p| p.profile = first_of(&result.profiles, p.number));
    marspot_sort::by_key(&mut panes, |p| p.sid);
    let five = |m: &BindMeta| m.refused_at.as_ref().is_some_and(|r| r.window == quota::Window::FiveHour);
    let mut refused_five: Vec<u64> = result.new_meta.iter().filter(|(_, m)| five(m)).map(|(sid, _)| *sid).collect();
    refused_five.sort_unstable();
    Snapshot { now, feed_at: Some(usage.generated_at), accounts, panes, live: result.sessions_seen.clone(), refused_five }
}

/// Each numbered profile's account as the feed reads it, `profiles`
/// pairing each with its address and `ids` with its account's id (see
/// `allocation_attrib`): the planner's input made from the
/// account model's reading.  The planner reads no balance, so no
/// wallet is read here.
pub(super) fn accounts_of(profiles: &[(u8, Option<String>)], ids: &[(u8, Option<String>)], usage: &marspot::cc_usage::CcUsage, now: i64) -> Vec<AccountIn> {
    let resets = marspot::agent_resets::read(now);
    profiles
        .iter()
        .filter(|(p, _)| first_of(profiles, *p) == *p)
        .filter_map(|(p, mail)| {
            let Found::Row(a) = row_of(usage, *p, mail.as_deref(), id_of(ids, *p)) else { return None };
            account_in(&account::account(*p, a, None, account::grants(&resets, *p), KAPPA_FABLE, now), now).map(|x| logged_in_window(x, &a.status))
        })
        .collect()
}

/// The number an account is planned under: one login at several numbers
/// is one account with one allowance, named by the first of them.  The
/// panes at the others count on it and are where they should be when it
/// is their target.
pub(super) fn first_of(profiles: &[(u8, Option<String>)], p: u8) -> u8 {
    let mail = profiles.iter().find(|(n, _)| *n == p).and_then(|(_, m)| m.as_ref());
    mail.and_then(|m| profiles.iter().find(|(_, x)| x.as_ref() == Some(m))).map_or(p, |(n, _)| *n)
}

/// An account that cannot log in is closed until a person logs it in,
/// not until its five-hour window renews: its window is not planned.
pub(super) fn logged_in_window(x: AccountIn, status: &str) -> AccountIn {
    if status == "auth_error" { AccountIn { five: None, ..x } } else { x }
}

/// The same for the logouts panes met (`logged_out`, profile to when),
/// each one standing while it is newer than the account's reading, as
/// the refused-pane sweep reads them (`quota::room::mark_logged_out`).
pub(super) fn seen_logged_out(accounts: &mut [AccountIn], logged_out: &IdMap<u8, i64>) {
    for a in accounts.iter_mut().filter(|a| logged_out.get(&a.profile).is_some_and(|at| *at > a.measured_at)) {
        a.five = None;
    }
}

/// The planner's view of account `a`: none without a week reading; a
/// Fable cap listed with no reading leaves the account no target for
/// Fable.
pub(super) fn account_in(a: &Account, now: i64) -> Option<AccountIn> {
    let week = a.window(Span::Week, &Scope::All)?;
    let fable = |w: &&Window| matches!(&w.scope, Scope::Model(l) if quota::same_model(fable_need::FABLE, l));
    let cap = a.windows.iter().find(fable);
    let week_renews = week.renews_at.unwrap_or(now + WEEK_S);
    Some(AccountIn {
        profile: a.profile,
        week_used: week.used?,
        fable_used: cap.and_then(|w| w.used),
        fable_known: !a.windows.iter().filter(fable).any(|w| w.used.is_none()),
        week_renews,
        fable_renews: cap.and_then(|w| w.renews_at).unwrap_or(week_renews),
        open: a.refusing != Some(true),
        measured_at: week.observed_at,
        supply: a.supply(None, now),
        five: a.window(Span::FiveHour, &Scope::All).and_then(|w| Some((w.used?, w.renews_at))),
    })
}

#[allow(clippy::too_many_arguments)] // one pane's view of the whole scan
fn pane_in(sid: u64, m: &BindMeta, result: &ScanResult, seen: &HashMap<PathBuf, SessionInfo>, marks: &IdMap<u64, i64>, rooms: &[(u8, Room)], now: i64) -> Option<PaneIn> {
    m.config_dir.as_ref()?;
    let model = result.new_models.get(&sid).map(String::as_str);
    let marked_at = marks.get(&sid).copied().filter(|since| now - since < MARK_FOR.as_secs() as i64);
    let marked = marked_at.is_some();
    let class = if marked || quota::needs_fable(model) { Class::Restricted } else { Class::Plain };
    let judged = if class == Class::Restricted { Some("fable") } else { model };
    let out = out_of(rooms, m, judged, result.agent_refused.get(&sid));
    Some(PaneIn {
        sid,
        profile: m.profile_num,
        number: m.profile_num,
        class,
        marked_at,
        refused_at: m.refused_at.as_ref().map(|r| r.at),
        resting: matches!(result.new_activity.get(&sid), Some(CcActivity::AwaitingUser)),
        helper: result.helpers.is_helper(sid),
        out,
        transcript: transcript_of(m, seen),
        session: Some(m.uuid.clone()).filter(|u| !u.is_empty()),
        cwd: m.project_dir.clone(),
    })
}

/// The session file of the pane bound by `m`.  `seen` keeps only a
/// project's few newest files, and a session whose background agents
/// write while it waits drops out of them; a pane given no transcript
/// for a scan is read again from the file's end and loses what was
/// written meanwhile, so the file is found by its own name then.
fn transcript_of(m: &BindMeta, seen: &HashMap<PathBuf, SessionInfo>) -> Option<PathBuf> {
    if let Some(s) = seen.values().find(|s| s.session_id == m.uuid) {
        return Some(s.jsonl_path.clone());
    }
    // the id comes from another process and is joined into a path
    if !super::argv::is_uuid(&m.uuid) {
        return None;
    }
    // the CLI names a project's directory by its path with every UTF-16
    // unit but an ASCII letter or digit made a dash (a character outside
    // the BMP is two).  Not matched: a path whose name the CLI cuts and
    // ends with a hash (very long ones); such a pane is found only while
    // the scan lists its file
    let project: String = m.project_dir.as_deref()?.chars().flat_map(|c| if c.is_ascii_alphanumeric() { std::iter::repeat_n(c, 1) } else { std::iter::repeat_n('-', c.len_utf16()) }).collect();
    let path = PathBuf::from(m.config_dir.as_deref()?).join("projects").join(project).join(format!("{}.jsonl", m.uuid));
    path.is_file().then_some(path)
}

/// Whether the pane bound by `m`, judged as `model`, is out: its account
/// cannot answer it now, or, judged as Fable, its background agents were
/// refused Fable (`agent`).  One definition for the refusal path and the
/// executor, so that a pane is never both's.
pub(super) fn out_of(rooms: &[(u8, Room)], m: &BindMeta, model: Option<&str>, agent: Option<&quota::Refusal>) -> bool {
    let out = |r: Option<&quota::Refusal>| rooms.iter().find(|(p, _)| *p == m.profile_num).is_some_and(|(_, room)| room.refused_for_now(model, r));
    let agent = agent.filter(|r| quota::needs_fable(model) && quota::needs_fable(Some(&r.model)));
    out(m.refused_at.as_ref()) || agent.is_some_and(|r| out(Some(r)))
}

/// The time in a fact's `at=<unix>` detail.
pub(super) fn at_of(detail: &str) -> Option<i64> {
    detail.strip_prefix("at=")?.parse().ok()
}

/// The main thread's `fable_need` file, read again when it changes.
#[derive(Debug)]
pub(super) struct MarksFile {
    path: PathBuf,
    mtime: Option<SystemTime>,
    marks: IdMap<u64, i64>,
}

impl MarksFile {
    pub(super) fn new(state_dir: PathBuf) -> Self {
        MarksFile { path: state_dir.join(fable_need::FILE), mtime: None, marks: IdMap::default() }
    }

    /// Each marked pane and since when, as of `now`.
    pub(super) fn read(&mut self, now: i64) -> &IdMap<u64, i64> {
        let mtime = std::fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        if mtime != self.mtime {
            self.mtime = mtime;
            let text = std::fs::read_to_string(&self.path).unwrap_or_default();
            self.marks = Marks::decode(&text, now).since_by_pane().collect();
        }
        &self.marks
    }
}

/// The logouts the main thread's refused-pane sweep has met, read again
/// from the file it keeps them in when that changes.
#[derive(Debug)]
pub(super) struct LogoutsFile {
    path: PathBuf,
    mtime: Option<SystemTime>,
    logged_out: IdMap<u8, i64>,
}

impl LogoutsFile {
    pub(super) fn new(state_dir: PathBuf) -> Self {
        LogoutsFile { path: state_dir.join(super::seen::FILE), mtime: None, logged_out: IdMap::default() }
    }

    /// Each profile a pane met logged out, and when.
    pub(super) fn read(&mut self) -> &IdMap<u8, i64> {
        let mtime = std::fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        if mtime != self.mtime {
            self.mtime = mtime;
            let text = std::fs::read_to_string(&self.path).unwrap_or_default();
            self.logged_out = super::seen::Seen::decode(&text).logged_out;
        }
        &self.logged_out
    }
}

#[cfg(test)]
#[path = "allocation_inputs_tests.rs"]
mod tests;
