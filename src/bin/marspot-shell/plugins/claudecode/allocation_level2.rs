//! The planner's pane schedule over Claude's panes, in shadow: worked
//! out on every scan that has a class plan and a pane, logged and
//! recorded, never executed.
//!
//! A full search runs when `trigger` says one is due (a refusal or an
//! account closing it did not foresee at once, the other reasons at
//! most once a minute); otherwise the standing structure is re-timed.
//! A full search whose structure is adopted is logged as `sched.plan`
//! and recorded as a `plan` fact (its id, the previous id, a digest of
//! the inputs, the structure); one that loses to the standing structure
//! is logged as `sched.plan.kept`, at most once per pane an hour.  A
//! committed switch that is cancelled or missed is logged as
//! `sched.plan.ended`.  The status file is written when a full search
//! changes it.
//!
//! `today=` in `sched.plan` lists, for each pane with one, the account
//! today's rule would move it to (its standing would-move), so a plan
//! line reads next to the `would_move` facts of the same panes.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use marspot_agent::quota::Quant;
use marspot_agent::sched::calib::Calib;
use marspot_agent::sched::forecast::Forecast;
use marspot_agent::sched::level1::Level1;
use marspot_agent::sched::level2::line::Said;
use marspot_agent::sched::level2::standing::{Standing, Verdict, structure_of};
use marspot_agent::sched::level2::trigger::{Now, Triggers};
use marspot_agent::sched::level2::{Input, Limits, Plan, pass, why};

use super::allocation_adapter::Allocation;
use super::allocation_inputs::Snapshot;
use super::allocation_level1::Inputs as ClassInputs;
use super::allocation_level2_input::{Built, build, digest};
use super::allocation_route;
use super::allocation_view::View;
use crate::plugins::allocation::{Class, KAPPA_FABLE};

#[path = "allocation_level2_exec.rs"]
mod exec;
#[path = "allocation_limits.rs"]
pub(in crate::plugins) mod limits;

use exec::{ExecRun, calib_line, offers_digest, watches, write_atomic};

const DAY_S: i64 = 86_400;
const KEPT_EVERY_S: i64 = 3600;
const REFUSALS_CAP: usize = 64;
const KEPT_CAP: usize = 64;
/// Switches whose change of J a plan logs at most.
const WHY_SAID: usize = 16;

pub(super) struct PanePlan {
    standing: Standing,
    triggers: Triggers,
    /// The pane speeds checked against what the accounts measure.
    calib: Calib,
    calib_q: Vec<Quant>,
    calib_asked: Vec<f64>,
    /// Refusals of the last day: when, whether the plan foresaw it, and
    /// the pane.
    refusals: VecDeque<(i64, bool, u64)>,
    /// When a refused pane's switch came after its refusal, a notice
    /// already running: foreseen, but late.
    late: VecDeque<i64>,
    refused_seen: HashMap<u64, i64>,
    /// Panes the last plan foresaw a refusal or held a switch for.
    foreseen: Vec<u64>,
    kept_said: HashMap<u64, i64>,
    status_path: PathBuf,
    status_said: String,
    ended_last: bool,
    /// Panes seen by the routing table's shadow, and whether a scan has run.
    seen: HashSet<u64>,
    seen_once: bool,
    route_said: String,
    /// The executor and what the last pass handed it.
    run: ExecRun,
    /// Plan passes run, full searches among them.
    pub passes: usize,
    pub full: usize,
    /// The pane in focus as of this scan: attended.
    pub focus: Option<u64>,
}

impl PanePlan {
    pub(super) fn new(state_root: &Path) -> Self {
        PanePlan {
            standing: Standing::default(),
            triggers: Triggers::default(),
            calib: Calib::default(),
            calib_q: Vec::new(),
            calib_asked: Vec::new(),
            refusals: VecDeque::new(),
            late: VecDeque::new(),
            refused_seen: HashMap::new(),
            foreseen: Vec::new(),
            kept_said: HashMap::new(),
            status_path: state_root.join("sched").join("status.json"),
            status_said: String::new(),
            ended_last: false,
            seen: HashSet::new(),
            seen_once: false,
            route_said: String::new(),
            run: ExecRun::new(state_root),
            passes: 0,
            full: 0,
            focus: None,
        }
    }

    /// Checks the pane speeds against the accounts' readings and scales
    /// them by the factor in force.  Each window that closes with a ratio,
    /// or while a factor other than 1 is in force, is logged as
    /// `sched.calib` with each counted account's loss and ask in points.
    fn calibrate(&mut self, b: &mut Built, now: i64, log: &mut Vec<(&'static str, String)>) {
        let (quants, asked) = (&mut self.calib_q, &mut self.calib_asked);
        quants.clear();
        quants.extend(b.accounts.iter().map(|x| x.q.clone()));
        asked.clear();
        asked.extend(quants.iter().map(|q| b.panes.iter().filter(|p| p.on == q.id).map(|p| p.speed[0] + p.speed[1]).sum::<f64>()));
        let closed = self.calib.observe(now, quants, asked, b.stale_feed);
        let f = self.calib.factor();
        if closed && (self.calib.closed.ratio.is_some() || f != 1.0) {
            log.push(("sched.calib", calib_line(&self.calib.closed, f)));
        }
        for p in &mut b.panes {
            p.speed = p.speed.map(|x| x * f);
            p.high = p.high.map(|x| x * f);
            p.lost_work *= f;
        }
    }

    /// One scan; log lines out.  Nothing runs without a class plan or a pane.
    pub(super) fn scan(&mut self, a: &mut Allocation, snap: &Snapshot, view: &View, forecast: Option<&Forecast>, class: Option<&(ClassInputs, Level1)>) -> Vec<(&'static str, String)> {
        let mut log = Vec::new();
        let Some(class) = class else { return log };
        if view.panes.is_empty() {
            return log;
        }
        self.passes += 1;
        let now = snap.now;
        let refused = self.note_refusals(snap);
        let limits = self.run.limits(limits::current());
        self.standing.inertia = Some(limits.inertia);
        let mut b = build(a, snap, view, forecast, class, &self.standing, &limits, self.focus);
        self.calibrate(&mut b, now, &mut log);
        let input = Input { accounts: &b.accounts, panes: &b.panes, young: b.young, window_full: KAPPA_FABLE, pi: b.pi, fleet_left: b.fleet_left, notices_left: limits.notices_per_hour, stale_feed: b.stale_feed, limits };
        let quants: Vec<_> = b.accounts.iter().map(|x| x.q.clone()).collect();
        let high: Vec<f64> = b.accounts.iter().map(|x| b.panes.iter().filter(|p| p.on == x.q.id).map(|p| p.high[0] + p.high[1]).sum()).collect();
        let mut counted: Vec<u64> = b.panes.iter().map(|p| p.sid).collect();
        marspot_sort::all(&mut counted);
        let offers = offers_digest(&class.0);
        let n = Now { at: now, accounts: &quants, high: &high, counted: &counted, offers, refused, ended: self.ended_last, outside: &b.outside };
        let due = self.triggers.due(&n);
        let prev = self.standing.id;
        let done = match due {
            Some(why) => {
                self.full += 1;
                let d = digest(&b);
                let r = pass::full(&mut self.standing, &input, d, now);
                self.triggers.searched(&n, &r.plan.empty.iter().map(|e| e[1]).collect::<Vec<_>>(), r.plan.cuts.get(1).copied().unwrap_or(1.0));
                self.after_full(a, &r, &input, &b, view, class, why.word(), prev, d, now, &mut log);
                Some(r)
            }
            None => pass::retime(&mut self.standing, &input, now),
        };
        self.ended_last = false;
        if let Some(r) = done.as_ref() {
            self.run.watch = watches(&r.plan, &input, &r.ended, now, &mut self.run.deadlines, &mut log);
        } else {
            self.run.watch.clear();
            self.run.deadlines.passed();
        }
        self.run.waits = marspot_agent::sched::level2::guard::waits(&input);
        if let Some(r) = &done {
            allocation_route::rebuild(&input, &r.plan, class.1.scen.as_ref(), forecast, due.is_some().then(|| allocation_route::others_now(now)), now);
        }
        self.route_shadow(view, due.is_some(), now, &mut log);
        if due.is_some() {
            log.extend(allocation_route::probe().into_iter().map(|l| ("sched.route.shadow", l)));
        }
        if let Some(r) = done {
            self.foreseen = r.plan.refusals.iter().map(|x| x.0).chain(r.plan.switches.iter().map(|s| s.sid)).collect();
            for (sid, why) in &r.ended.cancelled {
                log.push(("sched.plan.ended", format!("sid={sid} cancelled why={}", why.replace(' ', "_"))));
            }
            for sid in &r.ended.missed {
                log.push(("sched.plan.ended", format!("sid={sid} missed")));
            }
            self.ended_last = !r.ended.cancelled.is_empty() || !r.ended.missed.is_empty();
        }
        log
    }

    #[allow(clippy::too_many_arguments)] // one full search's outputs and what its line reads
    fn after_full(&mut self, a: &mut Allocation, r: &pass::Pass, input: &Input, b: &Built, view: &View, class: &(ClassInputs, Level1), why: &str, prev: u64, d: u64, now: i64, log: &mut Vec<(&'static str, String)>) {
        match &r.verdict {
            Some(Verdict::Adopted { changed }) if *changed > 0 || prev == 0 => {
                let today = today(a, view);
                let lim: &Limits = &input.limits;
                self.refusals.retain(|(at, _, _)| now - at < DAY_S);
                let fore = self.refusals.iter().filter(|x| x.1).count();
                self.late.retain(|at| now - at < DAY_S);
                let said = Said {
                    trigger: why,
                    id: self.standing.id,
                    prev,
                    bound: class.1.money.total,
                    fleet: (lim.fleet_per_day - b.fleet_left.min(lim.fleet_per_day), lim.fleet_per_day),
                    notices: (0, lim.notices_per_hour),
                    refusals: (fore, self.refusals.len() - fore),
                    late: self.late.len(),
                    today: &today,
                };
                log.push(("sched.plan", r.plan.line(input, &said)));
                log.push(("sched.plan.j", r.plan.j_line(self.standing.id)));
                // each switch's change of J, which the money and stall hours still overrule
                log.extend(why::reasons(input, &r.plan).iter().take(WHY_SAID).map(|w| ("sched.plan.why", w.line(self.standing.id))));
                let structure: Vec<String> = structure_of(&r.plan).iter().take(64).map(|(sid, to, o)| format!("{sid}>P{to}#{o}")).collect();
                let detail = format!("id={:016x} prev={prev:016x} digest={d:016x} trigger={why} {} structure={}", self.standing.id, input.limits.words(), if structure.is_empty() { "-".into() } else { structure.join(",") });
                a.event(now, 0, "plan", None, Class::Plain, detail, log);
                self.write_status(&r.plan, input, class, now, log);
            }
            Some(Verdict::Kept { standing, candidate, panes }) => {
                self.kept_said.retain(|_, at| now - *at < KEPT_EVERY_S);
                let fresh: Vec<u64> = panes.iter().copied().filter(|p| !self.kept_said.contains_key(p)).collect();
                if !fresh.is_empty() && self.kept_said.len() < KEPT_CAP {
                    for p in &fresh {
                        self.kept_said.insert(*p, now);
                    }
                    log.push(("sched.plan.kept", Plan::kept_line(*standing, *candidate, &fresh)));
                }
            }
            _ => {}
        }
    }

    /// Each pane that appeared since the last scan placed by the routing
    /// table in shadow, and the table logged when a full search changed it.
    fn route_shadow(&mut self, view: &View, full: bool, now: i64, log: &mut Vec<(&'static str, String)>) {
        for row in view.panes.iter().filter(|r| !r.4) {
            if self.seen.insert(row.0) && self.seen_once {
                log.push(("sched.route.shadow", allocation_route::shadow_pane("pane", row.0, row.2, row.3, None, Some(row.1), now).0));
            }
        }
        self.seen.retain(|sid| view.panes.iter().any(|r| r.0 == *sid));
        self.seen_once = true;
        if let Some(line) = allocation_route::line().filter(|l| full && *l != self.route_said) {
            log.push(("sched.route", line.clone()));
            self.route_said = line;
        }
    }

    fn write_status(&mut self, plan: &Plan, input: &Input, class: &(ClassInputs, Level1), now: i64, log: &mut Vec<(&'static str, String)>) {
        let pins: Vec<(u64, f64)> = input.panes.iter().filter_map(|p| self.standing.pinned_h(p.sid, now).map(|h| (p.sid, h))).collect();
        let claims: Vec<(u8, f64, f64)> = class.1.claims.iter().map(|c| (c.account, c.at_h, c.value)).collect();
        let body = plan.status(input, 0, self.standing.id, &class.1.reserve, &pins, &claims);
        if body == self.status_said {
            return;
        }
        self.status_said = body;
        let text = plan.status(input, now, self.standing.id, &class.1.reserve, &pins, &claims);
        // the go-live ladder rides in the same file, read by `marspot-peer svc status sched`
        let text = text.replacen('{', &format!("{{\"gate\":\"{}\",", self.run.exec.ladder.words()), 1);
        if let Err(e) = write_atomic(&self.status_path, &text) {
            log.push(("sched.status_failed", format!("{e}")));
        }
    }
}

/// Today's rule's standing would-move per pane: pane, account.
fn today(a: &Allocation, view: &View) -> Vec<(u64, u8)> {
    let mut v: Vec<(u64, u8)> = view.panes.iter().filter_map(|r| a.last.get(&r.0).and_then(|l| l.would).filter(|t| *t != r.1).map(|t| (r.0, t))).collect();
    marspot_sort::all(&mut v);
    v
}

#[cfg(test)]
#[path = "allocation_level2_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "allocation_fixture_gen.rs"]
mod fixture_gen;

#[cfg(test)]
#[path = "allocation_fixture_tests.rs"]
mod fixture_tests;
