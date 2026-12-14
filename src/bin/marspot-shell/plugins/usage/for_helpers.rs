//! Which account a new helper runs on, for each of the four agents.
//!
//! Claude, Kimi and Codex by their usage feeds, with the allocation's
//! rule for helpers (`quota::helper_pick`); Gemini writes no usage
//! anywhere, so the gemini plugin places its helpers.  Every call reads
//! the profiles and feeds from disk: off the shell's main loop.

use std::path::{Path, PathBuf};

use crate::plugins::allocation::choose::{HELPER_LAST_H, Mover};
use crate::plugins::allocation::helper::{Placement, Scene, place_by};
use crate::agentsvc::sched::Made;
use crate::plugins::allocation::replay::{Inputs, Rule, Why};
use crate::plugins::allocation::{Class, RHO0, waste};
use crate::plugins::claudecode::quota::helper_pick::{self, Accounts, Placed, Pool};
use crate::plugins::claudecode::quota::Room;
use crate::plugins::claudecode::rooms::unix_now;
use crate::plugins::handoff::{self, Agent};

#[path = "for_helpers_homes.rs"]
mod homes;
pub(in crate::plugins) use homes::{account, pick_account, take_turns};
use homes::default_home;
#[path = "for_helpers_text.rs"]
mod text;
pub(in crate::plugins) use text::{Limit, earliest_text, no_account_text, recoveries_text};
use text::recoveries;
#[path = "for_helpers_gate.rs"]
mod gate;
pub(in crate::plugins) use gate::{HELPER_HOURS, Want, reading_now};
#[path = "for_helpers_codex.rs"]
mod codex;
pub(in crate::plugins) use codex::codex_accounts;
#[path = "for_helpers_credits.rs"]
pub(in crate::plugins) mod credits;
pub(in crate::plugins) use credits::Credits;
#[path = "for_helpers_readings.rs"]
pub(in crate::plugins) mod readings;
pub(in crate::plugins) use readings::feed_model;

/// The account a helper is started on.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::plugins) struct HelperAccount {
    /// The profile number; 0 for the agent's default home.
    pub number: u8,
    pub dir: PathBuf,
    /// What to set in the helper's environment to run on it; empty for
    /// the default home.
    pub env: Vec<(&'static str, String)>,
    /// The reading of its model it stops at there; `None` where its
    /// model is not weighed by what it can still use.
    pub stop_at: Option<f64>,
    /// `stop_at` keeps a start whose credits are held off paid credits
    /// (`credits::Stop::held`).
    pub held_stop: bool,
    /// What the feed read of it when it was picked.
    pub readings: readings::Readings,
    /// Why it was taken past its default stop, where it was.
    pub past_stop: Option<String>,
}

pub(in crate::plugins) use super::claude::Login;

/// The login of the claude account at `dir`, as the keychain has it
/// when it answers `within`.
pub(in crate::plugins) fn claude_login(dir: &Path, within: std::time::Duration) -> Option<Login> {
    super::claude::read_login_within(dir, &PathBuf::from(std::env::var_os("HOME")?), within).login()
}

/// When an account can take a helper again.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::plugins) struct Recovery {
    pub number: u8,
    /// Unix seconds; `None` when the feed does not say.
    pub at: Option<i64>,
    /// Why it does not take it now, where that was weighed.
    pub why: Option<String>,
    /// Which limit turns it away.
    pub limit: Limit,
    /// It has paid credits that would take the work, held until a person
    /// allows them.
    pub credits: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(in crate::plugins) enum Pick {
    Account(HelperAccount),
    /// Every account refuses the model, or the agent has none.
    NoAccount(Vec<Recovery>),
}

/// [`pick_account`] among `homes` only.
///
/// Where a Codex start's credits are held, the homes it would pay on are
/// taken out first, whatever rule would weigh them: each is named in the
/// refusal, which never falls back to the default home.
pub(in crate::plugins) fn pick_among(agent: Agent, mut homes: Vec<(u8, PathBuf)>, model: Option<&str>, mut want: Want) -> Pick {
    let now = unix_now();
    if homes.is_empty() && matches!(agent, Agent::Claude | Agent::Codex) {
        let home = default_home(agent);
        return match home {
            Pick::Account(a) => match credits::held_on(agent, a.number, model, &want) {
                Some(r) => Pick::NoAccount(vec![r]),
                None => Pick::Account(held(agent, &want, a)),
            },
            home @ Pick::NoAccount(_) => home,
        };
    }
    let mut paying = Vec::new();
    homes.retain(|(n, _)| credits::held_on(agent, *n, model, &want).map(|r| paying.push(r)).is_none());
    if homes.is_empty() {
        return Pick::NoAccount(paying);
    }
    let numbers: Vec<u8> = homes.iter().map(|(n, _)| *n).collect();
    let model = feed_model(agent, model);
    let model = model.as_deref();
    let (pool, accounts, scene) = match agent {
        Agent::Gemini => return crate::plugins::gemini::helper_pick(&homes, model, now),
        Agent::Claude => {
            let (a, usage) = helper_pick::claude_accounts(&numbers, now);
            let scene = helper_pick::claude_scene(&numbers, &a.rooms, usage.as_ref(), now);
            (Pool::Claude, a, scene)
        }
        Agent::Kimi => {
            let a = crate::plugins::kimi::accounts::accounts_now(&numbers, now);
            let scene = helper_pick::rooms_scene(&a.rooms, &a.resets, model, now);
            (Pool::Kimi, a, scene)
        }
        Agent::Codex => {
            let a = codex_accounts(&numbers, marspot::cc_usage::read_codex(), now);
            let scene = helper_pick::rooms_scene(&a.rooms, &a.resets, model, now);
            (Pool::Codex, a, scene)
        }
    };
    if gate::applies(agent, &accounts, model) {
        want.claimable = gate::claimable(agent, now);
    }
    // only Claude's choices are logged: `alloc_events` is Claude's
    let events = (agent == Agent::Claude).then(helper_pick::events_dir);
    // the shared directory's lock, then the tally's, are held through the
    // whole choice: starts at the same moment, in this process or
    // another, are weighed one after another, each seeing the last
    let lock = match helper_pick::leases::pick_lock() {
        Ok(lock) => lock,
        Err(why) => return Pick::NoAccount(vec![Recovery { number: 0, at: None, why: Some(why), limit: Limit::Unknown, credits: false }]),
    };
    let pick = helper_pick::placed(pool, |placed| choose(agent, &homes, &accounts, &scene, model, &want, placed, now, events.as_deref()));
    if let Some(lock) = &lock {
        helper_pick::leases::flush(pool, lock);
    }
    match pick {
        Pick::NoAccount(mut r) => {
            r.extend(paying);
            Pick::NoAccount(r)
        }
        Pick::Account(a) => Pick::Account(held(agent, &want, a)),
    }
}

/// Account `a` with the stop it runs to on held credits.
fn held(agent: Agent, want: &Want, a: HelperAccount) -> HelperAccount {
    let stop = credits::held_stop(agent, a.number, want, a.stop_at);
    HelperAccount { stop_at: stop.at, held_stop: stop.held, ..a }
}

/// The pick among `homes` by what `accounts` says and what the core
/// reads of them, `scene`, counted in `placed`; with a line in the
/// `alloc_events` of `events`, where given, for each choice the core
/// made.  Where `scene`'s loads come from a view of the panes, the
/// helpers placed are settled against the helper panes it shows first:
/// the loads have those.
///
/// A plain helper the core would hold back for the Fable panes, were it
/// a pane that had to move, is started where it would go: a new helper
/// asked for now is not turned away for a shortfall that may never
/// come.  Its line, `held_back_start`, keeps what it cost.
///
/// A named model is weighed first by what it can still use on each
/// account (`gate`): only the accounts that can take it go to the rule,
/// and the account the rest of its batch is on is kept while it can.
#[allow(clippy::too_many_arguments)] // one choice, each input a separate reading
pub(in crate::plugins) fn choose(
    agent: Agent,
    homes: &[(u8, PathBuf)],
    accounts: &Accounts,
    scene: &Scene,
    model: Option<&str>,
    want: &Want,
    placed: &mut Placed,
    now: i64,
    events: Option<&Path>,
) -> Pick {
    match (&scene.shown, agent) {
        (Some(shown), _) => placed.settle(shown, now),
        // no view yet: a later feed does not say which helpers it counts
        (None, Agent::Claude) => placed.expire(now),
        (None, _) => placed.feed(accounts.feed_at, now),
    }
    let class = class_of(agent, &accounts.rooms, model);
    // Claude's helpers go by the one objective; the others know no restricted window
    let rule = if agent == Agent::Claude { Rule::waste(0) } else { Rule::Bands };
    let chosen = |kind: &str, n: u8, inputs: &Inputs| {
        if let Some(dir) = events {
            helper_pick::record_new(dir, now, kind, n, inputs, want.cwd.as_deref());
        }
        crate::agentsvc::sched::once(&Made { agent: agent.key(), sid: None, inputs, rule, did: Some((n, Why::Out.word())) }, None);
        Some(n)
    };
    let rate = if (agent, class) == (Agent::Claude, Class::Restricted) { RHO0 * helper_pick::fable_model().map_or(1.0, |(_, k)| k) } else { RHO0 };
    let gate = gate::applies(agent, accounts, model).then(|| gate::judge(agent, homes, accounts, scene, model, rate, placed, want, now));
    let gate = gate.filter(|g| want.named || g.any_fits(agent, model));
    let scene = gate.as_ref().map_or(scene, |g| &g.scene);
    let to = match gate.as_ref().and_then(|g| g.preferred(want)) {
        Some(n) => Some(n),
        None => match place_by(scene, Mover { class, rate, tokens: None, fable: None }, None, &placed.counts(), rule) {
            Placement::To(n, inputs) => chosen("placed", n, &inputs),
            // only the bands, which no Claude helper is placed by, hold one back
            Placement::HeldBack(n, inputs) => chosen("held_back_start", n, &inputs),
            Placement::Nowhere => match &gate {
                Some(g) => g.best(),
                None => helper_pick::unread_pick(&accounts.rooms, None, model, placed),
            },
        },
    };
    // past the default stop the most room decides, not the table
    let fits = |n: &u8| gate.as_ref().is_none_or(|g| g.fits(*n) && !g.past_stop);
    let open = |n: &u8| homes.iter().any(|(h, _)| h == n) && accounts.rooms.iter().any(|(h, r)| h == n && !r.refused_for(model)) && fits(n);
    let routed = events.filter(|_| agent == Agent::Claude).and_then(|dir| {
        use crate::plugins::claudecode::allocation_route::{Caller, shadow_helper};
        let by = Caller { dir, kind: "helper", sid: 0, class, today: to, did: "start" };
        shadow_helper(class, rate, to, now).used_if(|n| open(&n), now, &by)
    });
    let to = routed.or(to);
    // a run is held off credits where no plan is left, whatever the setting
    let paid = if to.is_none() && agent == Agent::Codex && want.credits == Credits::Allowed && want.stop_at.is_none() && want.run.is_none() {
        std::fs::read_to_string(marspot::cc_usage::own_codex_feed_path()).ok()
            .and_then(|body| codex::credit_profile(&body, homes, model, placed, now))
    } else { None };
    match to.or(paid) {
        Some(n) => {
            match want.run {
                Some(id) => placed.note_run(id, n, class, now, want.hours),
                None => placed.note(n, class, now),
            }
            let dir = homes.iter().find(|(h, _)| *h == n).map(|(_, d)| d.clone()).unwrap_or_default();
            let readings = readings::of(agent, accounts.rooms.iter().find(|(h, _)| *h == n).map(|(_, r)| r), model);
            let past_stop = paid.map(|_| format!("P{n} may use Codex credits because no plan account fits"))
                .or_else(|| gate.as_ref().and_then(|g| g.past_stop_text(n, model)));
            Pick::Account(HelperAccount { stop_at: gate.as_ref().and_then(|g| g.stop_at(n)), readings, past_stop, ..account(agent, n, dir) })
        }
        None => {
            let mut r = gate.as_ref().map_or_else(|| recoveries(accounts, model, now), |g| g.recoveries(accounts, model, want, now));
            // a helper that asked for a stop is never placed on credits
            if agent == Agent::Codex && want.credits == Credits::Held && want.stop_at.is_none() {
                credits::mark(&mut r, homes, model, now);
            }
            Pick::NoAccount(r)
        }
    }
}

/// The model a Claude helper started with none asked for runs: the
/// Fable model this machine's Fable panes run, where a Fable helper on
/// the account it would be placed on costs less than a plain one on
/// its own, else none (the account's own default).  Only for helpers: a
/// pane the person started keeps the model it was started with.
pub(in crate::plugins) fn claude_helper_model() -> Option<String> {
    let numbers: Vec<u8> = handoff::signed_in(Agent::Claude).iter().map(|(n, _)| *n).collect();
    if numbers.is_empty() {
        return None;
    }
    let (model, week_cost) = helper_pick::fable_model()?;
    let now = unix_now();
    let (accounts, usage) = helper_pick::claude_accounts(&numbers, now);
    let scene = helper_pick::claude_scene(&numbers, &accounts.rooms, usage.as_ref(), now);
    fable_saves(&scene, week_cost).then_some(model)
}

/// How long a helper is expected to run, hours: its work is a task, not
/// a pane people keep for days.
const HELPER_STAY_H: f64 = 2.0;

/// A Fable helper, whose work costs `week_cost` times the week a plain
/// helper's does, takes no more from the other panes than a plain one.
pub(in crate::plugins) fn fable_saves(scene: &Scene, week_cost: f64) -> bool {
    let p = waste::Params { stay_h: HELPER_STAY_H, ..waste::PARAMS };
    waste::restricted_helper(&scene.accounts, &scene.loads, RHO0, RHO0 * week_cost, scene.kappa, HELPER_LAST_H, &p)
}

/// The class a helper of `agent` on `model` is placed as.
fn class_of(agent: Agent, rooms: &[(u8, Room)], model: Option<&str>) -> Class {
    match agent {
        Agent::Claude => helper_pick::claude_class(model),
        _ => helper_pick::class_in(rooms, model),
    }
}

/// The recoveries of the claude accounts when every one of them
/// refuses `model`; None while one can take it.  Reads the feed and
/// places nothing.
pub(in crate::plugins) fn claude_all_refused(model: Option<&str>) -> Option<Vec<Recovery>> {
    let homes = handoff::signed_in(Agent::Claude);
    let numbers: Vec<u8> = homes.iter().map(|(n, _)| *n).collect();
    if numbers.is_empty() {
        return None;
    }
    let now = unix_now();
    let (accounts, usage) = helper_pick::claude_accounts(&numbers, now);
    let scene = helper_pick::claude_scene(&numbers, &accounts.rooms, usage.as_ref(), now);
    let model = feed_model(Agent::Claude, model);
    match choose(Agent::Claude, &homes, &accounts, &scene, model.as_deref(), &Want::new(Credits::now(), HELPER_HOURS, true), &mut Placed::default(), now, None) {
        Pick::NoAccount(r) => Some(r),
        Pick::Account(_) => None,
    }
}

#[cfg(test)]
#[path = "for_helpers_tests.rs"]
mod tests;
