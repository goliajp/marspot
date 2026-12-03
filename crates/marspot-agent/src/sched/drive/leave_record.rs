//! What the leave plan decided and believed of each account at the
//! moment of the line: how long the account lasts a plain pane and a
//! Fable pane, the speed of each of its windows the plan read, and the
//! speed it gave each pane on it.  It is derived, the shell's own belief
//! at `at`, not a reading: a replay reads the lines back as the plan's
//! inputs at that moment.  No pane's tokens are written, only speeds.
//!
//! The speeds move with every reading, so a line is written only on a
//! change (`Recorder`): the account's hours crossed `SHORT_H` or
//! `TARGET_H`, where the plan acts (by `BAND`), at most one line every
//! `CHANGE_GAP_S`; or the hours moved by a fifth (a quarter hour at
//! least) or the panes on it changed since the last line, at most one
//! every `GAP_S`.  An account writes at most 288 lines a day while the
//! shell runs; a restart or a silent update forgets the last lines and
//! writes one per account at once, so across restarts that is not
//! strict, and the event log's share for the kind (64 KiB a day) is the
//! cap.  All the accounts together wrote 33 KB on the busiest recorded
//! day.

use marspot_term::id_hash::IdMap;

use super::burn::{Outlook, SHORT_H, Speeds, Usage};
use super::leave::TARGET_H;
use crate::quota::room::Room;

/// The kind of the line.
pub const KIND: &str = "leave_plan";
/// The windows whose speeds are written, by the labels the speeds use.
pub const LABELS: [&str; 3] = ["7d", "5h", "fable"];
/// Hours past this are written as `inf` and are one value.
const TOP_H: f64 = 48.0;
/// The least time between two lines of an account but for a crossing.
pub const GAP_S: i64 = 900;
/// The least time between two lines of an account for a crossing.
pub const CHANGE_GAP_S: i64 = 300;
/// The share of the last hours written a change has to make.
const STEP: f64 = 0.2;
/// The least change in hours that is one.
const STEP_MIN_H: f64 = 0.25;
/// How far past a threshold, as a share of it, hours have to land to
/// have crossed it: hours wavering about one write nothing.
const BAND: f64 = 0.1;

/// What one plan says of one account.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Account {
    pub profile: u8,
    /// Hours until it refuses a plain pane, and a Fable pane; `None`
    /// while no bounding window's speed is known.
    pub hours: Option<f64>,
    pub fable_h: Option<f64>,
    /// Share of each of `LABELS` used per hour, as the plan read it.
    pub speeds: [Option<f64>; 3],
    /// Each pane taking part on it and its speed, share of a week an
    /// hour, by pane.
    pub panes: Vec<(u64, f64)>,
}

fn hours_word(h: Option<f64>) -> String {
    match h {
        None => "-".into(),
        Some(h) if !h.is_finite() || h >= TOP_H => "inf".into(),
        Some(h) => format!("{h:.3}"),
    }
}

fn speed_word(s: Option<f64>) -> String {
    s.map_or_else(|| "-".into(), |s| format!("{s:.5}"))
}

fn capped(h: Option<f64>) -> Option<f64> {
    h.map(|h| if h.is_finite() { h.min(TOP_H) } else { TOP_H })
}

/// `b` lies across a threshold the plan acts on from `a`, by `BAND` of
/// it at least, or one of them is unknown and the other not.
fn crossed(a: Option<f64>, b: Option<f64>) -> bool {
    match (capped(a), capped(b)) {
        (Some(a), Some(b)) => [SHORT_H, TARGET_H].iter().any(|t| (a < *t) != (b < *t) && (b - t).abs() >= BAND * t),
        (a, b) => a.is_some() != b.is_some(),
    }
}

/// `b` moved from `a` by a fifth of `a`, a quarter hour at least.
fn stepped(a: Option<f64>, b: Option<f64>) -> bool {
    match (capped(a), capped(b)) {
        (Some(a), Some(b)) => (a - b).abs() >= (STEP * a).max(STEP_MIN_H),
        (a, b) => a.is_some() != b.is_some(),
    }
}

impl Account {
    /// The line's detail.
    pub fn detail(&self) -> String {
        let panes: Vec<String> = self.panes.iter().map(|(s, v)| format!("{s}:{v:.5}")).collect();
        let [w, h5, f] = self.speeds.map(speed_word);
        let panes = if panes.is_empty() { "-".to_string() } else { panes.join(",") };
        format!("hours={} fable_h={} w={w} h5={h5} f={f} panes={panes}", hours_word(self.hours), hours_word(self.fable_h))
    }

    /// An account of a line's detail; `None` where it is not one.
    pub fn parse(profile: u8, detail: &str) -> Option<Account> {
        let get = |k: &str| detail.split(' ').find_map(|w| w.strip_prefix(k)?.strip_prefix('='));
        let num = |v: &str| match v {
            "-" => Some(None),
            "inf" => Some(Some(f64::INFINITY)),
            v => v.parse::<f64>().ok().map(Some),
        };
        let speeds = [num(get("w")?)?, num(get("h5")?)?, num(get("f")?)?];
        let mut panes = Vec::new();
        for p in get("panes")?.split(',').filter(|p| *p != "-") {
            let (s, v) = p.split_once(':')?;
            panes.push((s.parse().ok()?, v.parse().ok()?));
        }
        Some(Account { profile, hours: num(get("hours")?)?, fable_h: num(get("fable_h")?)?, speeds, panes })
    }

    /// A line of `self` is due after `last`, written `since` seconds ago.
    fn due_after(&self, last: &Account, since: i64) -> bool {
        let panes = last.panes.iter().map(|p| p.0).ne(self.panes.iter().map(|p| p.0));
        let crossed = crossed(last.hours, self.hours) || crossed(last.fable_h, self.fable_h);
        let step = stepped(last.hours, self.hours) || stepped(last.fable_h, self.fable_h);
        (since >= CHANGE_GAP_S && crossed) || (since >= GAP_S && (step || panes))
    }
}

/// The last line written of each account, and when.
#[derive(Default)]
pub struct Recorder {
    last: IdMap<u8, (i64, Account)>,
}

impl Recorder {
    /// Of `accounts`, a plan's at `now` (unix seconds), those a line is
    /// due for, each remembered as written; an account the plan has
    /// not had for `GAP_S` is forgotten, so one left out of a pass or
    /// two (its room unread) still keeps its gap.
    pub fn due(&mut self, accounts: Vec<Account>, now: i64) -> Vec<Account> {
        self.last.retain(|p, (at, _)| now - *at < GAP_S || accounts.iter().any(|a| a.profile == *p));
        let mut out = Vec::new();
        for a in accounts {
            if self.last.get(&a.profile).is_none_or(|(at, w)| a.due_after(w, now - at)) {
                self.last.insert(a.profile, (now, a.clone()));
                out.push(a);
            }
        }
        out
    }

    /// Accounts remembered.
    pub fn len(&self) -> usize {
        self.last.len()
    }

    pub fn is_empty(&self) -> bool {
        self.last.is_empty()
    }
}

/// The account as a plan reads it: its outlook's hours for a plain and
/// a Fable pane, nothing added; its windows' speeds.
pub fn of(profile: u8, speeds: &Speeds, account: &Usage, room: &Room, now: i64, panes: Vec<(u64, f64)>) -> Account {
    let o = Outlook { speeds, account, room, now };
    let speeds = LABELS.map(|l| speeds.per_hour(&account.email, l));
    let none = super::burn::Load::default();
    Account { profile, hours: o.hours_left(None, none, None), fable_h: o.hours_left(Some("fable"), none, None), speeds, panes }
}

#[cfg(test)]
#[path = "leave_record_tests.rs"]
mod tests;
