//! The scheduler simulator: a policy run against a world, in simulated
//! seconds, as the live scheduler would run it.
//!
//! `script` is what a run plays (accounts, renewals, each pane's turns),
//! read from trace lines (`trace`): a collected trace, or the lines `gen`
//! draws for a world of `world` from a load fitted to one; the closed
//! loop's old world is made by `synth`.  `engine` plays it as discrete events: between two
//! events every speed holds and each account is drawn down in a straight
//! line, an account running out between events gets an event at that
//! second (`fleet`), and after each event the policy has a pass through
//! `drive::Policy`, the same code the shell drives (`policy`, `obs`).
//! A pass is also run where the policy's `due` names a moment, or every
//! two seconds in the dense mode the tests compare it with.  `acct` is
//! the quota of a windowed and a credited account, `price` the run in J's
//! terms settled week by week, `matching` the flow that charges a lapse
//! only against demand its own account could have served.
//!
//! The same (policy, world, seed) gives the same bits on every machine:
//! every random draw comes from a stream keyed by them (`gen::rng`), the
//! floats go through `detmath`, nothing is ordered by a hash.

pub mod acct;
pub mod calibrate;
pub mod desk;
pub mod engine;
pub mod five;
pub mod fleet;
pub mod gauge;
pub mod r#gen;
pub mod matching;
pub mod obs;
pub mod policy;
pub mod price;
pub mod script;
pub mod shadow;
pub mod state;
pub mod synth;
pub mod trace;
pub mod self_check;
pub mod verdict;
pub mod world;

use crate::sched::level2::Limits;
use crate::sched::level2::objective::Params;
use crate::sched::switch_cost::Shares;

pub use policy::Kind;
pub use price::Terms;
pub use script::Script;

/// One run.
pub struct Config<'a> {
    pub script: &'a Script,
    pub policy: Kind,
    /// The world's name and the seed key the random streams.
    pub world: &'a str,
    pub seed: u64,
    /// Pass every two seconds besides the events and `due`.
    pub dense: bool,
    /// Weeks run and not counted.
    pub warmup: usize,
    pub params: Params,
    pub limits: Limits,
    pub shares: Option<[Shares; 4]>,
    /// A refused pane stalls this long, seconds.
    pub tau_ref_s: i64,
    /// Of the week used, what a window reset gives back.
    pub theta: f64,
    /// How often the accounts are read, seconds.
    pub read_s: i64,
    /// Every pane speed the policies are shown is times this.
    pub bias: f64,
    /// Accounts lost for good.
    pub loss: Option<world::Loss>,
    /// Accounts that come (true) or go (false) while the run goes on:
    /// when, account.
    pub roster: &'a [(i64, u8, bool)],
    /// Recorded moves played as they happened: when, pane, account.
    pub moves: &'a [(i64, u64, u8)],
    /// Moments the accounts are sampled at (`Outcome::record`).
    pub probes: &'a [i64],
    /// Accounts set as recorded after a reset: when, account, week and
    /// window left.
    pub sets: &'a [(i64, u8, f64, f64)],
    /// What the record says came before the run.
    pub before: Option<&'a engine::Before>,
    /// When the shell's feed brought the accounts, as the record has it:
    /// the row's moment and the moment measured.  None: every `read_s`,
    /// with outages drawn at random.
    pub feeds: &'a [(i64, i64)],
    /// Each pane's binding after the shell started anew (when, pane):
    /// what the shell had measured of it is gone.
    pub rebinds: &'a [(i64, u64)],
    /// Today's rule decides beside the record's moves and acts on nothing.
    pub shadow: Option<&'a shadow::Shadow>,
    /// Log v5's scenarios of the layout as it stands every half hour
    /// (`sim.v5.eval`), for the value and v5 policies.
    pub probe: bool,
    /// Beside the record's moves, ask v5 about this pane at each reading
    /// (`sim.v5.pane`), for the `actual` policy.
    pub ask: Option<u64>,
    /// The accounts' five-hour windows; none in most worlds.
    pub five: Option<five::FiveWorld>,
    /// Five-hour windows as a record read them at its start, shown to
    /// the rules as the shell's feed shows them.  Given, they stand in
    /// for the world's.
    pub fives: &'a [five::Start],
}

impl<'a> Config<'a> {
    pub fn new(script: &'a Script, policy: Kind, world: &'a str, seed: u64) -> Config<'a> {
        let params = Params::STEADY;
        Config { script, policy, world, seed, dense: false, warmup: 1, params, limits: Limits::STEADY, shares: None, tau_ref_s: (params.tau_ref_h * 3600.0) as i64, theta: acct::THETA, read_s: 300, bias: 1.0, loss: None, roster: &[], moves: &[], probes: &[], sets: &[], before: None, feeds: &[], rebinds: &[], shadow: None, probe: false, ask: None, five: None, fives: &[] }
    }

    /// A run of world `w`: its name keys the streams, its view and its
    /// losses are the engine's.
    pub fn of_world(script: &'a Script, policy: Kind, w: &'a world::World, seed: u64) -> Config<'a> {
        Config { bias: w.view.bias, loss: w.loss, five: five::of_world(w.name), ..Config::new(script, policy, w.name, seed) }
    }
}

/// World `w`'s script for `weeks` under `seed`: drawn from `fit` as
/// trace lines and read back, or the closed loop's old world.
pub fn script(w: &world::World, fit: Option<&r#gen::Fit>, seed: u64, weeks: u32) -> Result<Script, String> {
    match w.source {
        world::Source::OldLoop => Ok(synth::generate(&synth::old(&w.load), seed, weeks as usize)),
        world::Source::Generated => {
            let fit = fit.ok_or_else(|| format!("world {} is generated: it needs a fitted trace", w.name))?;
            let lines: String = r#gen::generate(fit, w, seed, weeks).into_iter().map(|l| l.1).collect();
            let mut s = trace::read(&lines)?;
            s.resets = r#gen::resets::draw(fit.resets, w.name, seed, s.end);
            s.resets_per_day = fit.resets;
            Ok(s)
        }
    }
}

/// What a run gives: each counted week's terms, their sum, and a digest
/// of every week's terms and every line the policy logged.
#[derive(Clone, Debug)]
pub struct Outcome {
    pub weeks: Vec<Terms>,
    /// The days `weeks` cover: the run's end is rarely a week's end, so
    /// the last of them is mostly a part.
    pub days: f64,
    pub sum: Terms,
    pub digest: u64,
    /// What the policy logged and the moves made, with when.
    pub log: Vec<(i64, &'static str, String)>,
    pub passes: u64,
    pub searches: u64,
    pub events: u64,
    /// Wall seconds in the policy's passes (not part of the digest).
    pub policy_s: f64,
    /// Wall seconds by part, as `policy::Driver::split` (not part of the
    /// digest).
    pub split: [f64; 5],
    /// The accounts sampled and run out (not part of the digest).
    pub record: engine::Record,
    /// The demand short in each five minutes, `[Fable, other]` weeks (not
    /// part of the digest).
    pub short: Vec<[f64; 2]>,
    /// Every refusal and switch of the counted weeks with its price (not
    /// part of the digest).
    pub charges: Vec<price::Charge>,
}

struct Fnv(u64);

impl Fnv {
    fn eat(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = (self.0 ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
        }
    }

    fn terms(&mut self, t: &Terms) {
        let f = [t.lapse_w, t.lapse_f, t.lapse_w_charged, t.lapse_f_charged, t.unmet, t.unmet_att, t.refusal_cost, t.switch_cost, t.credits, t.credits_lapsed, t.credited_unmet, t.total];
        for x in f {
            self.eat(&x.to_bits().to_le_bytes());
        }
        self.eat(&t.refusals.to_le_bytes());
        self.eat(&t.switches.to_le_bytes());
    }
}

fn add(a: &mut Terms, b: &Terms) {
    a.lapse_w += b.lapse_w;
    a.lapse_f += b.lapse_f;
    a.lapse_w_charged += b.lapse_w_charged;
    a.lapse_f_charged += b.lapse_f_charged;
    a.unmet += b.unmet;
    a.unmet_att += b.unmet_att;
    a.refusals += b.refusals;
    a.refusal_cost += b.refusal_cost;
    a.switches += b.switches;
    a.switch_cost += b.switch_cost;
    a.credits += b.credits;
    a.credits_lapsed += b.credits_lapsed;
    a.credited_unmet += b.credited_unmet;
    a.total += b.total;
    a.used += b.used;
    a.pane_h += b.pane_h;
    a.stranded += b.stranded;
    a.measured += b.measured;
}

fn outcome(cfg: &Config, weeks: Vec<Terms>, drv: &policy::Driver, events: u64) -> Outcome {
    let weeks: Vec<Terms> = weeks.into_iter().skip(cfg.warmup).collect();
    let mut sum = Terms::default();
    let mut h = Fnv(0xcbf2_9ce4_8422_2325);
    for w in &weeks {
        add(&mut sum, w);
        h.terms(w);
    }
    // a renewal's line reports what the terms already count
    for (t, tag, line) in drv.log.iter().filter(|l| l.1 != "sim.renew") {
        h.eat(&t.to_le_bytes());
        h.eat(tag.as_bytes());
        h.eat(line.as_bytes());
    }
    let days = (cfg.script.end - cfg.warmup as i64 * script::WEEK_S).max(0) as f64 / 86_400.0;
    Outcome { weeks, days, sum, digest: h.0, log: drv.log.clone(), passes: drv.passes, searches: drv.searches, events, policy_s: drv.spent, split: drv.split, record: engine::Record::default(), short: Vec::new(), charges: Vec::new() }
}

/// One run of `cfg`.
pub fn run(cfg: &Config) -> Outcome {
    engine::run(cfg)
}

#[cfg(test)]
mod quota_tests;
#[cfg(test)]
mod gen_run_tests;
#[cfg(test)]
mod price_tests;
#[cfg(test)]
mod replay_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod worlds_tests;
#[cfg(test)]
mod gauge_tests;
