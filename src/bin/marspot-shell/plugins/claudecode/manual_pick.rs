//! Placements a person made by hand.
//!
//! A pane switched from its badge (a click or a menu row), whose model
//! was changed by a `/model` confirmed at the keyboard, or whose claude
//! the person started in it themselves (`By::Hand`), stays
//! where the person put it: no automatic move of any kind (the refusal
//! path, leaving early, the planner's orders and notices, resting
//! moves, spreading) takes it from there.  Two things end that: a
//! refusal newer than the pick, of the model the pane now runs, and the
//! week of the account it was placed on renewing (the person placed it
//! against that week's readings).  An older refusal, a Fable mark from
//! before the pick, or the feed reading another model spent does not.
//! A claude started by hand also stops holding its pane when another
//! process takes its place there.
//!
//! The pick also drops the pane's Fable mark: from then on it is judged
//! by the model it runs.  The pick time stays after the pick ends, as
//! the floor below which a Fable refusal read again from the resumed
//! conversation does not mark the pane again.
//!
//! Persisted (`manual_pick.tsv`, one row per pane): an L1 self-update
//! starts a new process, and a pick lost there lets the next pass move
//! the pane after all.

use marspot_term::id_hash::IdMap;

use super::quota::Refusal;
use crate::plugins::pidtree::ProcId;
use super::{BindMeta, ClaudecodePlugin, ScanResult};
use crate::plugins::{LogLevel, PluginHost};

#[path = "closed_panes.rs"]
mod closed_panes;
#[path = "manual_pick_week.rs"]
mod week;

pub(super) use week::Reading;
use week::Week;

pub(super) const FILE: &str = "manual_pick.tsv";

/// How the person placed the pane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum By {
    /// a badge click, a menu row or a `/model`
    Pick,
    /// the person started this claude in the pane
    Hand(ProcId),
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Pick {
    /// Unix seconds of the pick.
    at: i64,
    /// The pane stays where it was put; false once a refusal or a new
    /// week ended that, the pick time kept as the refusal floor.
    active: bool,
    /// The account it was placed on, once known.
    profile: Option<u8>,
    /// That account's week as first read after the pick.
    week: Option<Week>,
    by: By,
}

/// The panes a person placed.  Bounded by the panes: a pane known to be
/// closed is forgotten.
#[derive(Debug, Default)]
pub(super) struct Picks {
    by_pane: IdMap<u64, Pick>,
    missing: closed_panes::Missing,
    dirty: bool,
}

impl Picks {
    pub(super) fn note(&mut self, sid: u64, at: i64, profile: Option<u8>) {
        self.place(sid, Pick { at, active: true, profile, week: None, by: By::Pick });
    }

    /// The person started claude `id` in pane `sid` at `at`, on `profile`.
    pub(super) fn note_hand(&mut self, sid: u64, at: i64, profile: Option<u8>, id: ProcId) {
        self.place(sid, Pick { at, active: true, profile, week: None, by: By::Hand(id) });
    }

    fn place(&mut self, sid: u64, pick: Pick) {
        self.dirty |= self.by_pane.insert(sid, pick) != Some(pick);
    }

    /// How and when pane `sid` was placed, while it stays there.
    pub(super) fn held(&self, sid: u64) -> Option<(By, i64)> {
        self.by_pane.get(&sid).filter(|p| p.active).map(|p| (p.by, p.at))
    }

    /// Pane `sid` runs `bound` now: has a claude started there by hand
    /// that is not it gone, its hold standing still?
    pub(super) fn exited(&self, sid: u64, bound: ProcId) -> bool {
        self.by_pane.get(&sid).is_some_and(|p| p.active && matches!(p.by, By::Hand(id) if id != bound))
    }

    /// When the person placed pane `sid`, while it stays there.
    pub(super) fn at(&self, sid: u64) -> Option<i64> {
        self.by_pane.get(&sid).filter(|p| p.active).map(|p| p.at)
    }

    /// The last pick of pane `sid`, whether or not it still holds: a
    /// Fable refusal older than this is not the pane's to be marked for.
    pub(super) fn floor(&self, sid: u64) -> Option<i64> {
        self.by_pane.get(&sid).map(|p| p.at)
    }

    /// One scan at `now` that saw `seen`; `also`: other panes facts are
    /// kept for.  A pick whose pane is known to be closed is dropped.
    pub(super) fn pass(&mut self, seen: &[u64], also: impl Iterator<Item = u64>, now: i64) {
        self.missing.pass(self.by_pane.keys().copied().chain(also).collect::<Vec<_>>().into_iter(), seen, now);
        let before = self.by_pane.len();
        let missing = &self.missing;
        self.by_pane.retain(|sid, _| !missing.closed(*sid, now));
        self.dirty |= self.by_pane.len() != before;
    }

    /// Pane `sid` is known to be closed.
    pub(super) fn closed(&self, sid: u64, now: i64) -> bool {
        self.missing.closed(sid, now)
    }

    pub(super) fn release(&mut self, sid: u64) {
        if let Some(p) = self.by_pane.get_mut(&sid).filter(|p| p.active) {
            p.active = false;
            self.dirty = true;
        }
    }

    pub(super) fn sids(&self) -> impl Iterator<Item = u64> + '_ {
        self.by_pane.iter().filter(|(_, p)| p.active).map(|(sid, _)| *sid)
    }

    /// How many panes are held by a claude started by hand, and by a pick.
    pub(super) fn counts(&self) -> (usize, usize) {
        let hand = self.by_pane.values().filter(|p| p.active && matches!(p.by, By::Hand(_))).count();
        (hand, self.sids().count() - hand)
    }

    /// The refusal that lifts the pick of pane `sid`: one newer than
    /// the pick that applies to `model`, the model the pane runs.  A
    /// lost login is not one: the person may be logging in again there.
    pub(super) fn lifted_by<'a>(&self, sid: u64, model: Option<&str>, refusals: [Option<&'a Refusal>; 2]) -> Option<&'a Refusal> {
        let at = self.at(sid)?;
        refusals.into_iter().flatten().find(|r| r.at > at && !r.logged_out && r.applies_to(model))
    }

    /// The account pane `sid` was placed on, taken as `bound` where the
    /// pick did not name one.
    fn profile(&mut self, sid: u64, bound: u8) -> Option<u8> {
        let p = self.by_pane.get_mut(&sid).filter(|p| p.active)?;
        if p.profile.is_none() {
            p.profile = Some(bound);
            self.dirty = true;
        }
        p.profile
    }

    /// Has the week pane `sid` was placed against renewed, by `reading`
    /// of its account at `now`?
    fn week_renewed(&mut self, sid: u64, reading: Reading, now: i64) -> bool {
        let Some(p) = self.by_pane.get_mut(&sid).filter(|p| p.active) else { return false };
        let (renewed, week) = week::read(p.week, reading, p.at, now);
        self.dirty |= p.week != Some(week);
        p.week = Some(week);
        renewed
    }

    /// One line per pane, when anything changed since the last call.
    fn changed(&mut self) -> Option<String> {
        if !std::mem::take(&mut self.dirty) {
            return None;
        }
        let mut lines: Vec<String> = self
            .by_pane
            .iter()
            .map(|(sid, p)| {
                let profile = p.profile.map_or("-".into(), |n| n.to_string());
                format!("{sid}\t{}\t{}\t{profile}\t{}\t{}\n", p.at, u8::from(p.active), week::encode(p.week), by_word(p.by))
            })
            .collect();
        marspot_sort::all(&mut lines);
        Some(lines.concat())
    }

    /// What `changed` wrote; a line that does not read is dropped.  A
    /// line of only `sid  at` is an active pick; one without its eighth
    /// field (an older build's) is a pick.
    pub(super) fn decode(text: &str) -> Self {
        let by_pane = text
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.split('\t').collect();
                let (sid, at) = (f.first()?.parse().ok()?, f.get(1)?.parse().ok()?);
                let active = f.get(2).is_none_or(|a| *a != "0");
                let profile = f.get(3).and_then(|p| p.parse().ok());
                let week = week::decode(&mut f.iter().skip(4).take(3).copied());
                let by = match f.get(7) {
                    None => By::Pick,
                    Some(w) => read_by(w)?,
                };
                Some((sid, Pick { at, active, profile, week, by }))
            })
            .collect();
        Picks { by_pane, missing: Default::default(), dirty: false }
    }
}

/// `pick`, or `hand:<pid>:<start_us>`.
fn by_word(by: By) -> String {
    match by {
        By::Pick => "pick".into(),
        By::Hand(id) => format!("hand:{}:{}", id.pid, id.start_us),
    }
}

fn read_by(w: &str) -> Option<By> {
    if w == "pick" {
        return Some(By::Pick);
    }
    let mut f = w.strip_prefix("hand:")?.split(':');
    Some(By::Hand(ProcId { pid: f.next()?.parse().ok()?, start_us: f.next()?.parse().ok()? }))
}

impl ClaudecodePlugin {
    /// A person placed pane `sid` at `at` (unix seconds), on `profile`
    /// where the pick names it: it stays there, and is judged by the
    /// model it runs from now on.  A move already announced for it, by
    /// the refusal path or by the planner's executor, is called off.
    pub(super) fn picked_by_hand(&mut self, host: &dyn PluginHost, sid: u64, at: i64, profile: Option<u8>) {
        self.picks.note(sid, at, profile);
        self.countdown_person(host, sid, "picked");
        let unmarked = self.fable_need.forget(sid);
        if let (Some(t), Some(meta)) = (self.stranded.get_mut(&sid), self.last_meta.get(&sid)) {
            super::switching::refused_timed::call_off(host, t, sid, meta, "picked");
        }
        super::allocation_exec::picked_now(sid);
        host.log(LogLevel::Info, "quota.picked_by_hand", &format!("sid={sid} at={at} fable_mark_dropped={unmarked}"));
        host.log(LogLevel::Info, "svc.switch.person", &format!("sid={sid} col=P2 on=1 why=picked since={at}"));
        self.persist_picks(host);
        self.persist_fable_need(host);
    }

    /// Does pane `sid` stay where a person put it (a pick, or a claude
    /// started there by hand)?  What `person_of` reads for the
    /// table's P1 and P2 columns.  A refusal newer than the pick,
    /// of the model it runs, ends the pick, and the pane is judged as
    /// any other from then on.
    pub(super) fn left_where_picked(&mut self, host: &dyn PluginHost, sid: u64, meta: &BindMeta, model: Option<&str>, result: &ScanResult) -> Option<(By, i64)> {
        let held = self.picks.held(sid)?;
        let refusals = [meta.refused_at.as_ref(), result.agent_refused.get(&sid)];
        let Some(r) = self.picks.lifted_by(sid, model, refusals) else { return Some(held) };
        let line = format!("sid={sid} on P{}: refused {} at {} after the pick", meta.profile_num, r.model, r.at);
        self.lift_pick(host, sid, "refused", &line);
        None
    }

    /// Picks whose account's week renewed since the pick end: what the
    /// person weighed was that week.  `reading`: an account's week by
    /// profile, as the feed gives it.
    pub(super) fn picks_by_week(&mut self, host: &dyn PluginHost, result: &ScanResult, reading: impl Fn(u8) -> Option<Reading>, now: i64) {
        let mut sids: Vec<u64> = self.picks.sids().collect();
        marspot_sort::all(&mut sids);
        for sid in sids {
            let Some(bound) = result.new_meta.get(&sid).map(|m| m.profile_num) else { continue };
            let Some(profile) = self.picks.profile(sid, bound) else { continue };
            let Some(r) = reading(profile) else { continue };
            if self.picks.week_renewed(sid, r, now) {
                self.lift_pick(host, sid, "week_renewed", &format!("sid={sid} on P{bound}: the week of P{profile} renewed after the pick"));
            }
        }
    }

    /// The `/model` confirmations the keyboard sent since the last pass,
    /// each a pick of the pane it was typed in, on its account.
    pub(super) fn take_model_picks(&mut self, host: &dyn PluginHost) {
        for (sid, at) in super::model_guard::take_confirmed() {
            let profile = self.last_meta.get(&sid).map(|m| m.profile_num);
            self.picked_by_hand(host, sid, at, profile);
        }
    }

    pub(super) fn load_picks(&mut self, host: &dyn PluginHost) {
        let Ok(dir) = host.state_dir() else { return };
        if let Ok(text) = std::fs::read_to_string(dir.join(FILE)) {
            self.picks = Picks::decode(&text);
        }
    }

    pub(super) fn persist_picks(&mut self, host: &dyn PluginHost) {
        let Some(text) = self.picks.changed() else { return };
        let Ok(dir) = host.state_dir() else { return };
        if let Err(e) = std::fs::write(dir.join(FILE), text) {
            host.log(LogLevel::Warn, "quota.picks_persist_failed", &format!("{e}"));
        }
    }
}
