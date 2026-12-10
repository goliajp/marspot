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
//! is logged as `sched.plan.kept`, at most once per pane an hour.  One
//! that finds the standing structure again keeps the plan's id and
//! writes no plan line; such searches are counted and logged as
//! `sched.plan.again` at most once an hour, how many and how many of
//! them ran because the standing plan stopped holding, so a search that
//! keeps coming back stays in sight.  A committed switch that is
//! cancelled or missed is logged as `sched.plan.ended`.  The status file
//! is written when a full search changes it.
//!
//! `today=` in `sched.plan` lists, for each pane with one, the account
//! today's rule would move it to (its standing would-move), so a plan
//! line reads next to the `would_move` facts of the same panes.

use marspot_term::id_hash::{IdMap, IdSet};
use std::path::{Path, PathBuf};

use marspot_agent::sched::drive::{Obs, Planner, Refusals, planner};
use marspot_agent::sched::forecast::Forecast;
use marspot_agent::sched::level1::Level1;
use marspot_agent::sched::level2::line::Said;
use marspot_agent::sched::level2::standing::{Verdict, structure_of};
use marspot_agent::sched::level2::{Input, Limits, Plan, pass, why};

use super::allocation_adapter::Allocation;
use super::allocation_inputs::Snapshot;
use super::allocation_level1::Inputs as ClassInputs;
use super::allocation_level2_input::{Built, build};
use super::allocation_route;
use super::allocation_view::View;
use crate::plugins::allocation::{Class, KAPPA_FABLE};

#[path = "allocation_calib.rs"]
mod calib_file;
#[path = "allocation_level2_exec.rs"]
mod exec;
#[path = "allocation_limits.rs"]
pub(in crate::plugins) mod limits;
#[path = "allocation_spread.rs"]
mod spread;
#[path = "allocation_v5.rs"]
mod v5_shadow;

use exec::{ExecRun, offers_digest, write_atomic};

const KEPT_EVERY_S: i64 = 3600;
const AGAIN_EVERY_S: i64 = 3600;
const KEPT_CAP: usize = 64;
/// Switches whose change of J a plan logs at most.
const WHY_SAID: usize = 16;

pub(super) struct PanePlan {
    /// The planner as a pass drives it, and the refusals it is judged by.
    drive: Planner,
    refusals: Refusals,
    kept_said: IdMap<u64, i64>,
    again: Again,
    status_path: PathBuf,
    status_said: String,
    calib_file: calib_file::CalibFile,
    /// Panes seen by the routing table's shadow, and whether a scan has run.
    seen: IdSet<u64>,
    seen_once: bool,
    route_said: String,
    /// The executor and what the last pass handed it.
    run: ExecRun,
    /// Plan passes run, full searches among them.
    pub passes: usize,
    pub full: usize,
    /// The pane in focus as of this scan: attended.
    pub focus: Option<u64>,
    spread: spread::Spread,
    v5: v5_shadow::Shadow,
    #[cfg(test)]
    frames: Option<Vec<due_tests::Frame>>,
}

impl PanePlan {
    pub(super) fn new(state_root: &Path) -> Self {
        let (calib_file, kept) = calib_file::CalibFile::open(state_root);
        let mut drive = Planner::default();
        if let Some(c) = kept {
            drive.restore_calib(c);
        }
        PanePlan {
            drive,
            refusals: Refusals::default(),
            kept_said: IdMap::default(),
            again: Again::default(),
            status_path: state_root.join("sched").join("status.json"),
            status_said: String::new(),
            calib_file,
            seen: IdSet::default(),
            seen_once: false,
            route_said: String::new(),
            run: ExecRun::new(state_root),
            passes: 0,
            full: 0,
            focus: None,
            spread: Default::default(),
            v5: Default::default(),
            #[cfg(test)]
            frames: None,
        }
    }

    /// Checks the pane speeds against the accounts' readings and scales
    /// them by the factor in force.  Each window that closes with a ratio,
    /// or while a factor other than 1 is in force, is logged as
    /// `sched.calib` with each counted account's loss and ask in points.
    fn calibrate(&mut self, b: &mut Built, now: i64, log: &mut Vec<(&'static str, String)>) {
        let quants: Vec<_> = b.accounts.iter().map(|x| x.q.clone()).collect();
        let asked: Vec<f64> = quants.iter().map(|q| b.panes.iter().filter(|p| p.on == q.id).map(|p| p.speed[0] + p.speed[1]).sum::<f64>()).collect();
        let (f, line) = self.drive.calibrate(now, &quants, &asked, b.stale_feed);
        log.extend(line.map(|l| ("sched.calib", l)));
        planner::scale(&mut b.panes, f);
        self.calib_file.save(&self.drive, now, log);
    }

    /// One scan; log lines out.  Nothing runs without a class plan or a pane.
    /// What the last scan valued of moving panes off the wrong kind of
    /// room, for the main thread.
    pub(super) fn spread_moves(&self) -> Vec<marspot_agent::sched::level2::value::Valued> {
        self.spread.moves()
    }

    pub(super) fn scan(&mut self, a: &mut Allocation, snap: &Snapshot, view: &View, forecast: Option<&Forecast>, class: Option<&(ClassInputs, Level1)>) -> Vec<(&'static str, String)> {
        let mut log = Vec::new();
        self.spread.begin();
        let Some(class) = class else { return log };
        if view.panes.is_empty() {
            return log;
        }
        self.passes += 1;
        let now = snap.now;
        let refused = self.refusals.note(now, snap.panes.iter().filter_map(|p| Some((p.sid, p.refused_at?))), &snap.live);
        let limits = self.run.limits(limits::current());
        let mut b = build(a, snap, view, forecast, class, &self.drive.standing, &limits, self.focus);
        self.calibrate(&mut b, now, &mut log);
        let input = Input { accounts: &b.accounts, panes: &b.panes, young: b.young, window_full: KAPPA_FABLE, pi: b.pi, fleet_left: b.fleet_left, notices_left: limits.notices_per_hour, stale_feed: b.stale_feed, limits };
        log.extend(self.spread.scan(&input, now));
        if v5_shadow::on(&marspot::settings::get().sched) {
            log.extend(self.v5.scan(&input, forecast, || v5_shadow::fives(&snap.accounts, now), now));
        }
        let obs = Obs { now, input: &input, refused, offers: offers_digest(&class.0), outside: &b.outside, digest: None, today: None };
        #[cfg(test)]
        if let Some(f) = self.frames.as_mut() {
            f.push(due_tests::Frame::of(&obs));
        }
        let ran = self.drive.pass(&obs);
        if let (Some(why), Some(r)) = (ran.due, ran.done.as_ref()) {
            self.full += 1;
            self.after_full(a, r, &input, &b, view, class, why.word(), ran.prev, now, &mut log);
        }
        self.run.watch = self.drive.watch(&ran, &input, now, &mut log);
        self.run.waits = marspot_agent::sched::level2::guard::waits(&input);
        if let Some(r) = &ran.done {
            allocation_route::rebuild(&input, &r.plan, class.1.scen.as_ref(), forecast, ran.due.is_some().then(|| allocation_route::others_now(now)), now);
        }
        self.route_shadow(view, ran.due.is_some(), now, &mut log);
        if ran.due.is_some() {
            log.extend(allocation_route::probe().into_iter().map(|l| ("sched.route.shadow", l)));
        }
        if let Some(r) = &ran.done {
            self.refusals.planned(&r.plan);
        }
        Planner::ended_lines(&ran, &mut log);
        log
    }

    #[allow(clippy::too_many_arguments)] // one full search's outputs and what its line reads
    fn after_full(&mut self, a: &mut Allocation, r: &pass::Pass, input: &Input, b: &Built, view: &View, class: &(ClassInputs, Level1), why: &str, prev: u64, now: i64, log: &mut Vec<(&'static str, String)>) {
        let id = self.drive.standing.id;
        match &r.verdict {
            Some(Verdict::Adopted { changed }) if *changed > 0 || prev == 0 => {
                let today = today(a, view);
                let lim: &Limits = &input.limits;
                let (fore, unfore, late) = self.refusals.of_day(now);
                let said = Said {
                    trigger: why,
                    id,
                    prev,
                    bound: class.1.money.total,
                    fleet: (lim.fleet_per_day - b.fleet_left.min(lim.fleet_per_day), lim.fleet_per_day),
                    notices: (0, lim.notices_per_hour),
                    refusals: (fore, unfore),
                    late,
                    today: &today,
                };
                log.push(("sched.plan", r.plan.line(input, &said)));
                log.push(("sched.plan.j", r.plan.j_line(id)));
                // each switch's change of J, which the money and stall hours still overrule
                log.extend(why::reasons(input, &r.plan).iter().take(WHY_SAID).map(|w| ("sched.plan.why", w.line(id))));
                let structure: Vec<String> = structure_of(&r.plan).iter().take(64).map(|(sid, to, o)| format!("{sid}>P{to}#{o}")).collect();
                let d = marspot_agent::sched::drive::digest(input);
                let detail = format!("id={id:016x} prev={prev:016x} digest={d:016x} trigger={why} {} structure={}", input.limits.words(), if structure.is_empty() { "-".into() } else { structure.join(",") });
                a.event(now, 0, "plan", None, Class::Plain, detail, log);
                self.write_status(&r.plan, input, class, now, log);
            }
            // the standing structure found again: the same id, no plan line
            Some(Verdict::Adopted { .. }) => {
                log.extend(self.again.note(why, id, now).map(|l| ("sched.plan.again", l)));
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
        let pins: Vec<(u64, f64)> = input.panes.iter().filter_map(|p| self.drive.standing.pinned_h(p.sid, now).map(|h| (p.sid, h))).collect();
        let claims: Vec<(u8, f64, f64)> = class.1.claims.iter().map(|c| (c.account, c.at_h, c.value)).collect();
        let body = plan.status(input, 0, self.drive.standing.id, &class.1.reserve, &pins, &claims);
        if body == self.status_said {
            return;
        }
        self.status_said = body;
        let text = plan.status(input, now, self.drive.standing.id, &class.1.reserve, &pins, &claims);
        // the go-live ladder rides in the same file, read by `marspot-peer svc status sched`
        let text = text.replacen('{', &format!("{{\"gate\":\"{}\",", self.run.exec.ladder.words()), 1);
        if let Err(e) = write_atomic(&self.status_path, &text) {
            log.push(("sched.status_failed", format!("{e}")));
        }
    }
}

/// Full searches that found the standing structure again since the last
/// `sched.plan.again` line.
#[derive(Debug, Default)]
struct Again {
    searches: usize,
    unheld: usize,
    since: i64,
    said_at: Option<i64>,
}

impl Again {
    /// One more such search, triggered by `why`; the line when one is due.
    fn note(&mut self, why: &str, id: u64, now: i64) -> Option<String> {
        if self.searches == 0 {
            self.since = now;
        }
        self.searches += 1;
        self.unheld += usize::from(why == "unheld");
        if self.said_at.is_some_and(|at| now - at < AGAIN_EVERY_S) {
            return None;
        }
        let line = format!("plan={:08x} searches={} unheld={} since={}", id as u32, self.searches, self.unheld, self.since);
        *self = Again { said_at: Some(now), ..Again::default() };
        Some(line)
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

#[cfg(test)]
#[path = "allocation_fixture_due_tests.rs"]
mod due_tests;
