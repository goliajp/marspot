//! The accounts that can take a helper or a batch command on a named
//! model, before the allocation's rule weighs them: what that model can
//! still use there, after what the panes already there are expected to
//! use while it runs, and its reading against its stop
//! (`quota::allowance`).  An account that cannot is taken out of the
//! scene, with the reason kept for the answer when none can.

use std::path::PathBuf;

use crate::plugins::allocation::allowance::{self, Ask, Around, Fit, Out};
use crate::plugins::allocation::helper::Scene;
use crate::plugins::allocation::{Class, KAPPA_FABLE, Load, RHO0};
use crate::plugins::claudecode::quota::helper_pick::{Accounts, Placed, recovers_at};
use crate::plugins::claudecode::seen::Resets;
use crate::plugins::handoff::Agent;

use super::Recovery;
use super::credits::Credits;

/// What the work asks of an account besides its model.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::plugins) struct Want {
    /// What it may do where only paid credits are left.
    pub credits: Credits,
    /// How long it is expected to run, hours.
    pub hours: f64,
    /// The reading it stops at, as asked; `None` for each account's default.
    pub stop_at: Option<f64>,
    /// The account the rest of its batch went to.
    pub prefer: Option<u8>,
    /// Resets a person could claim, per account, by kind: said where no
    /// account takes the work, never claimed here.
    pub claimable: Vec<(u8, String)>,
    /// The model was named by the caller, so it is never given up for
    /// want of an account; one filled in for it gives way to the
    /// ordinary pick where no account can take it.
    pub named: bool,
    /// The directory it will work in, for the record of where it went.
    pub cwd: Option<String>,
    /// A batch command's id: counted where it goes for `hours` only,
    /// until it says it ended, rather than as a pane.
    pub run: Option<u64>,
    /// Nothing looks at a stop it is given once it started: a pane the
    /// keeper opens again.
    pub unwatched: bool,
}

impl Want {
    /// `hours` of work on a model the caller `named` or one filled in
    /// for it, that may do with paid credits what `credits` says; no
    /// stop, no batch.
    pub fn new(credits: Credits, hours: f64, named: bool) -> Want {
        Want { credits, hours, stop_at: None, prefer: None, claimable: Vec::new(), named, cwd: None, run: None, unwatched: false }
    }

    /// Nothing enforces a stop it is given: a run only prints its stop.
    pub fn stop_unwatched(&self) -> bool {
        self.unwatched || self.run.is_some()
    }
}

/// A helper's default budget, hours.
pub(in crate::plugins) const HELPER_HOURS: f64 = marspot_peer::control::request::helper::DEFAULT_BUDGET_MIN as f64 / 60.0;

/// Every account judged, and the scene with only those that fit.
#[derive(Debug)]
pub(super) struct Gate {
    pub fits: Vec<(u8, Fit)>,
    pub outs: Vec<(u8, Out)>,
    pub scene: Scene,
    /// No account was under its default stop with the room its panes are
    /// expected to use, so `fits` are the accounts with the model left.
    pub past_stop: bool,
    /// Accounts with their reading under the highest stop that still
    /// had no room under it: what marspot placed there booked it.
    pub booked: Vec<u8>,
}

/// Whether `model` is weighed by what it can still use: a named model,
/// with a feed to read it from.
pub(super) fn applies(agent: Agent, accounts: &Accounts, model: Option<&str>) -> bool {
    model.is_some() && accounts.feed_at > 0 && agent != Agent::Gemini
}

/// The share of a week a full cap of `model` is worth on `agent`.
fn kappa_of(agent: Agent, model: Option<&str>) -> f64 {
    if agent == Agent::Claude && crate::plugins::claudecode::quota::helper_pick::claude_class(model) == Class::Restricted { KAPPA_FABLE } else { 1.0 }
}

/// What else uses account `n`: the panes `scene` shows there, the
/// helpers `placed` there that it does not show yet, as panes, and the
/// runs `placed` there, each held for its own length.
fn around(n: u8, accounts: &Accounts, scene: &Scene, placed: &Placed, model: Option<&str>, now: i64) -> Around {
    let hours = |at: i64| ((at - now) as f64 / 3600.0).max(0.0);
    let mut a = match scene.accounts.iter().position(|q| q.id == n) {
        Some(i) => Around { load: scene.loads.get(i).copied().unwrap_or_default(), week_h: scene.accounts[i].t, cap_h: scene.accounts[i].tf, held: Load::default() },
        None => {
            let room = accounts.rooms.iter().find(|(h, _)| *h == n).map(|(_, r)| r);
            let week_h = room.map_or(0.0, |r| hours(r.reset_7d().min(now + 7 * 86_400)));
            let none = Resets::default();
            let resets = accounts.resets.iter().find(|(h, _)| *h == n).map_or(&none, |(_, r)| r);
            let cap = model.and_then(|m| resets.models.iter().find(|(l, _)| crate::plugins::allocation::room::same_model(m, l))).map(|(_, at)| *at);
            Around { load: Load::default(), week_h, cap_h: cap.filter(|at| *at > now).map_or(week_h, hours), held: Load::default() }
        }
    };
    let ours = ours(n, placed);
    a.load.add(Class::Restricted, ours.load.restricted);
    a.load.add(Class::Plain, ours.load.plain);
    a.held = ours.held;
    a
}

/// What marspot itself placed on account `n` and the readings do not
/// show yet: the helpers `placed` there, as panes, and its runs, each
/// held for its own length; other processes' leases there likewise.
fn ours(n: u8, placed: &Placed) -> Around {
    let mut a = Around::default();
    for (_, class, k) in placed.helper_counts().iter().filter(|(id, _, _)| *id == n) {
        a.load.add(*class, RHO0 * f64::from(*k));
    }
    for r in placed.runs().iter().filter(|r| r.account == n) {
        a.held.add(r.class, RHO0 * r.hours);
    }
    for (_, class, used) in placed.foreign_held().iter().filter(|(id, _, _)| *id == n) {
        a.held.add(*class, *used);
    }
    a
}

/// Judge every account of `homes` for work on `model` at `rate`.
#[allow(clippy::too_many_arguments)] // one judgment, each input a separate reading
pub(super) fn judge(agent: Agent, homes: &[(u8, PathBuf)], accounts: &Accounts, scene: &Scene, model: Option<&str>, rate: f64, placed: &Placed, want: &Want, now: i64) -> Gate {
    let ask = Ask { model, kappa: kappa_of(agent, model), rate, hours: want.hours, stop_at: want.stop_at };
    let (mut fits, mut outs) = (Vec::new(), Vec::new());
    for (n, room) in accounts.rooms.iter().filter(|(n, _)| homes.iter().any(|(h, _)| h == n)) {
        match allowance::judge(room, &around(*n, accounts, scene, placed, model, now), &ask, now) {
            Ok(f) => fits.push((*n, f)),
            Err(o) => outs.push((*n, o)),
        }
    }
    let past_stop = fits.is_empty() && want.named && want.stop_at.is_none();
    let mut booked = Vec::new();
    if past_stop {
        (fits, booked) = past_stop_fits(accounts, &outs, &ask, placed, now);
    }
    let past_stop = past_stop && !fits.is_empty();
    if past_stop {
        marspot::lx_info!("helpers.allowance", &format!("{} {}: none under its default stop, past it [{}]", agent.key(), model.unwrap_or("-"), fits.iter().map(|(n, f)| format!("P{n} {:.1} left", f.left * 100.0)).collect::<Vec<_>>().join(", ")));
    }
    let keep: Vec<bool> = scene.accounts.iter().map(|q| fits.iter().any(|(n, _)| *n == q.id)).collect();
    let mut kept = scene.clone();
    kept.accounts = scene.accounts.iter().zip(&keep).filter(|(_, k)| **k).map(|(q, _)| q.clone()).collect();
    kept.loads = scene.loads.iter().zip(&keep).filter(|(_, k)| **k).map(|(l, _)| *l).collect();
    let line = |v: &[(u8, String)]| v.iter().map(|(n, w)| format!("P{n} {w}")).collect::<Vec<_>>().join(", ");
    let fit_words: Vec<(u8, String)> = fits.iter().map(|(n, f)| (*n, format!("at {:.0}% stop {:.0}%", f.reading * 100.0, f.stop_at * 100.0))).collect();
    let out_words: Vec<(u8, String)> = outs.iter().map(|(n, o)| (*n, o.why(model.unwrap_or("default")))).collect();
    marspot::lx_info!("helpers.allowance", &format!("{} {}: fit [{}] out [{}]", agent.key(), model.unwrap_or("-"), line(&fit_words), line(&out_words)));
    if fits.is_empty() && !outs.is_empty() && outs.iter().all(|(_, o)| matches!(o, Out::Stale(_))) {
        marspot::lx_warn!("helpers.allowance", &format!("{} {}: every account skipped, {}", agent.key(), model.unwrap_or("-"), stale_words()));
    }
    Gate { fits, outs, scene: kept, past_stop, booked }
}

/// The accounts of `outs` held back only by the default stop or the room
/// kept for the panes there, judged with the highest stop and with only
/// what marspot already placed there taken off: an account with the
/// model left takes work its caller named rather than have it refused.
/// `spare` is then the room left, so the most room ranks first.  The
/// others under that stop are `booked`: with nothing of marspot's
/// there, the room under it is more than nothing.
fn past_stop_fits(accounts: &Accounts, outs: &[(u8, Out)], ask: &Ask, placed: &Placed, now: i64) -> (Vec<(u8, Fit)>, Vec<u8>) {
    let past = Ask { stop_at: Some(allowance::STOP_MOST), rate: 0.0, ..*ask };
    let (mut fits, mut booked) = (Vec::new(), Vec::new());
    for (n, _) in outs.iter().filter(|(_, o)| matches!(o, Out::AtStop { .. } | Out::Short { .. })) {
        let Some((_, room)) = accounts.rooms.iter().find(|(h, _)| h == n) else { continue };
        match allowance::judge(room, &ours(*n, placed), &past, now) {
            Ok(f) if f.spare > 0.0 => fits.push((*n, f)),
            Err(Out::AtStop { .. }) => {}
            _ => booked.push(*n),
        }
    }
    (fits, booked)
}

/// What every account being stale means, as words.
pub(super) fn stale_words() -> String {
    format!("usage readings older than {} min", allowance::STALE_S / 60)
}

impl Gate {
    /// Whether any account takes the work; where none does, says so in
    /// the log with the ordinary pick taken instead.
    pub fn any_fits(&self, agent: Agent, model: Option<&str>) -> bool {
        if self.fits.is_empty() {
            marspot::lx_info!("helpers.allowance", &format!("{} {}: filled in, not asked for, and no account can take it; the ordinary pick instead", agent.key(), model.unwrap_or("-")));
        }
        !self.fits.is_empty()
    }

    pub fn fits(&self, n: u8) -> bool {
        self.fits.iter().any(|(m, _)| *m == n)
    }

    pub fn stop_at(&self, n: u8) -> Option<f64> {
        self.fits.iter().find(|(m, _)| *m == n).map(|(_, f)| f.stop_at)
    }

    /// The account the rest of the batch is on, while it still fits.
    /// Past the default stop, the account with the most of the model left.
    pub fn preferred(&self, want: &Want) -> Option<u8> {
        if self.past_stop {
            return self.best();
        }
        want.prefer.filter(|n| self.fits(*n))
    }

    /// Why work went to `n` past its default stop, as words; `None` where
    /// it went under it.
    pub fn past_stop_text(&self, n: u8, model: Option<&str>) -> Option<String> {
        let name = model.unwrap_or("the default model");
        let f = self.fits.iter().find(|(m, _)| *m == n).map(|(_, f)| f).filter(|_| self.past_stop)?;
        let held = self.outs.iter().find(|(m, _)| *m == n).map_or_else(String::new, |(_, o)| format!(" (under its default stop: {})", o.why(name)));
        Some(format!(
            "placed past the default stop line: no account was under it, and P{n} has the most room for {name}, {:.1} points of room under {stop:.0}% at {:.0}% now{held}; it stops at {stop:.0}%",
            f.spare * 100.0,
            f.reading * 100.0,
            stop = f.stop_at * 100.0
        ))
    }

    /// Where the rule finds none: the fit with the most to spare.
    pub fn best(&self) -> Option<u8> {
        self.fits.iter().max_by(|a, b| a.1.spare.total_cmp(&b.1.spare).then(b.0.cmp(&a.0))).map(|(n, _)| *n)
    }

    /// Each account and when it takes the work again, with why it does
    /// not now and the resets a person could claim there.
    pub fn recoveries(&self, accounts: &Accounts, model: Option<&str>, want: &Want, now: i64) -> Vec<Recovery> {
        let none = Resets::default();
        let at = |n: u8| {
            let room = accounts.rooms.iter().find(|(h, _)| *h == n).map(|(_, r)| r)?;
            let r = accounts.resets.iter().find(|(h, _)| *h == n).map_or(&none, |(_, r)| r);
            recovers_at(room, r, model, now)
        };
        self.outs
            .iter()
            .map(|(n, o)| {
                let kinds: Vec<&str> = want.claimable.iter().filter(|(m, _)| m == n).map(|(_, k)| k.as_str()).collect();
                let room = accounts.rooms.iter().find(|(h, _)| h == n).map(|(_, r)| r);
                let (limit, mut why) = super::text::limit_why(o, room, model, want.stop_at.is_some(), self.booked.contains(n));
                if !kinds.is_empty() {
                    why.push_str(&format!("; P{n} has a claimable {} reset, which only a person claims", kinds.join("/")));
                }
                Recovery { number: *n, at: at(*n), why: Some(why), limit, credits: false }
            })
            .collect()
    }
}

/// The resets of `agent`'s accounts a person could claim now, by kind.
pub(super) fn claimable(agent: Agent, now: i64) -> Vec<(u8, String)> {
    let mut out = Vec::new();
    for a in marspot::agent_resets::read(now).into_iter().filter(|a| a.agent == agent.key()) {
        for g in a.resets.grants.iter().filter(|g| g.left.is_some_and(|l| l > 0) && g.usable_now != Some(false)) {
            out.push((a.profile, g.kind.clone()));
        }
    }
    out
}

/// The reading of `model` (as the agent names it) on account `n` of
/// `agent` now, as a stop is compared with; None where the feed has no
/// fresh reading of it.  Reads the feed.
pub(in crate::plugins) fn reading_now(agent: Agent, n: u8, model: &str) -> Option<f64> {
    let model = super::feed_model(agent, Some(model))?;
    let now = crate::plugins::claudecode::rooms::unix_now();
    let accounts = match agent {
        Agent::Claude => crate::plugins::claudecode::quota::helper_pick::claude_accounts(&[n], now).0,
        Agent::Codex => super::codex_accounts(&[n], marspot::cc_usage::read_codex(), now),
        Agent::Kimi => crate::plugins::kimi::accounts::accounts_now(&[n], now),
        Agent::Gemini => return None,
    };
    let (_, room) = accounts.rooms.into_iter().find(|(h, _)| *h == n)?;
    allowance::fresh_reading(&room, Some(&model), kappa_of(agent, Some(&model)), now)
}

#[cfg(test)]
#[path = "for_helpers_gate_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "for_helpers_runs_tests.rs"]
mod runs_tests;

#[cfg(test)]
#[path = "for_helpers_past_stop_tests.rs"]
mod past_stop_tests;
