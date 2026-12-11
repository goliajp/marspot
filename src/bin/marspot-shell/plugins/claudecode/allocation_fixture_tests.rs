//! A made-up day of Claude panes and account readings (`fixture_gen`:
//! every pane's account, class, turns and use, every account reading)
//! run through the scan worker's allocation path a minute at a time,
//! with the executor in shadow and live: every line it logs, every
//! order it hands the main thread and every file it writes reads the
//! same as recorded.  Refusals are added where a busy pane's account
//! reads spent, and the feed is held back for forty minutes once.
//! `MARSPOT_TEST_SCHED_FIXTURE` names another day in the same rows to run
//! as well; its digests are printed, not checked.

use marspot_term::id_hash::IdMap;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use marspot_agent::sched::level2::ladder::{Ladder, Step};

use super::super::allocation_adapter::{Allocation, events_dir};
use super::super::allocation_exec::Person;
use super::super::allocation_forecast::Forecasting;
use super::super::allocation_inputs::{AccountIn, PaneIn, Snapshot};
use super::super::allocation_level1::ClassPlan;
use super::super::allocation_more::Hold;
use super::super::allocation_prices::{Tokens, weeks};
use super::PanePlan;
use super::due_tests::Frame;
use crate::plugins::allocation::Class;

/// The made-up day's seed and first second (2026-12-01T00:00Z).
const SEED: u64 = 0x5eed_2026_1201;
const START: i64 = 1_796_083_200;
const STEP_S: i64 = 60;
const OUTAGE: (i64, i64) = (10 * 3600, 10 * 3600 + 40 * 60);
/// The digest and line count of each mode's output, with no other
/// agent signed in: the run says so, so the machine's own codex or kimi
/// accounts do not reach the route lines.
const SHADOW: (u64, usize) = (0xea40_7ead_82ab_e522, 8620);
const LIVE: (u64, usize) = (0x6c63_a6f9_80bb_1d53, 8629);

struct Pane {
    profile: u8,
    class: Class,
    resting: bool,
    refused_at: Option<i64>,
}

#[derive(Default)]
struct World {
    accounts: BTreeMap<u8, AccountIn>,
    panes: BTreeMap<u64, Pane>,
    replies: usize,
}

fn iso(t: i64) -> String {
    let (days, s) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", s / 3600, s / 60 % 60, s % 60)
}

impl World {
    fn apply(&mut self, f: &[&str], start: i64, tx: &Path) {
        let at: i64 = f[0].parse().unwrap();
        match f[1] {
            "acct" if !(OUTAGE.0..OUTAGE.1).contains(&(at - start)) => {
                let profile: u8 = f[2].parse().unwrap();
                let fable = (f[4] != "-").then(|| f[4].parse().unwrap());
                let n = |k: usize| f[k].parse::<i64>().unwrap();
                let a = AccountIn { profile, week_used: f[3].parse().unwrap(), fable_used: fable, fable_known: fable.is_some(), week_renews: n(5), fable_renews: n(6), open: f[7] == "1", measured_at: n(8), supply: Vec::new(), five: None };
                self.accounts.insert(profile, a);
            }
            "pane" => {
                let (sid, profile) = (f[2].parse().unwrap(), f[3].parse().unwrap());
                let class = match f[4] {
                    "fable" => Class::Restricted,
                    "plain" => Class::Plain,
                    _ => self.panes.get(&sid).map_or(Class::Plain, |p| p.class),
                };
                let p = self.panes.entry(sid).or_insert(Pane { profile, class, resting: true, refused_at: None });
                (p.profile, p.class) = (profile, class);
            }
            "end" => {
                self.panes.remove(&f[2].parse().unwrap());
            }
            "turn" => {
                if let Some(p) = self.panes.get_mut(&f[2].parse().unwrap()) {
                    p.resting = f[3] == "rest";
                }
            }
            "use" => {
                let model = if f[3] == "fable" { "claude-fable-5-2" } else { "claude-opus-5-5" };
                let unit = weeks(model, &Tokens { output: 1_000_000, ..Tokens::default() });
                let out = (f[4].parse::<f64>().unwrap() / 100.0 / unit * 1e6).round() as u64;
                self.replies += 1;
                let line = format!(r#"{{"type":"assistant","timestamp":"{}","message":{{"id":"m{}","model":"{model}","usage":{{"input_tokens":0,"output_tokens":{out}}}}}}}"#, iso(at), self.replies);
                let path = tx.join(format!("{}.jsonl", f[2]));
                let mut text = fs::read_to_string(&path).unwrap_or_default();
                text.push_str(&line);
                text.push('\n');
                fs::write(&path, text).unwrap();
            }
            _ => {}
        }
    }

    /// A busy pane on an account that reads spent for its class is refused once.
    fn refuse(&mut self, now: i64) {
        for p in self.panes.values_mut() {
            let spent = self.accounts.get(&p.profile).is_some_and(|a| a.week_used >= 0.99 || (p.class == Class::Restricted && a.fable_used.is_some_and(|f| f >= 0.99)));
            if !spent {
                p.refused_at = None;
            } else if !p.resting && p.refused_at.is_none() {
                p.refused_at = Some(now);
            }
        }
    }

    fn snapshot(&self, now: i64, tx: &Path) -> Snapshot {
        let panes: Vec<PaneIn> = self
            .panes
            .iter()
            .map(|(sid, p)| PaneIn { sid: *sid, profile: p.profile, number: p.profile, class: p.class, marked_at: None, refused_at: p.refused_at, resting: p.resting, helper: false, out: p.refused_at.is_some(), transcript: Some(tx.join(format!("{sid}.jsonl"))), session: None, cwd: None })
            .collect();
        let feed_at = self.accounts.values().map(|a| a.measured_at).max();
        Snapshot { now, feed_at, accounts: self.accounts.values().cloned().collect(), live: panes.iter().map(|p| p.sid).collect(), panes, refused_five: Vec::new() }
    }
}

fn files(dir: &Path, root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd {
        let p = e.unwrap().path();
        if p.is_dir() {
            files(&p, root, out);
        } else {
            out.push(p.strip_prefix(root).unwrap().to_path_buf());
        }
    }
}

fn run(fixture: &str, live: bool) -> String {
    run_with(fixture, live, false).0
}

/// The made-up day in shadow, with what each scan handed the planner.
pub(super) fn run_framed() -> (String, Vec<Frame>) {
    run_with(&super::fixture_gen::day(SEED, START), false, true)
}

/// Every line the path logs and every order, a scan at a time, then
/// every file under the state root; with `framed`, the planner's input
/// of each scan.
fn run_with(fixture: &str, live: bool, framed: bool) -> (String, Vec<Frame>) {
    let root = std::env::temp_dir().join(format!("marspot-sched-fixture-{}-{}", if live { "live" } else { "shadow" }, std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (state, tx) = (root.join("state"), root.join("tx"));
    fs::create_dir_all(state.join("sched")).unwrap();
    fs::create_dir_all(&tx).unwrap();
    if live {
        fs::write(state.join("sched").join("gate.txt"), Ladder { step: Step::D, ..Ladder::default() }.encode()).unwrap();
    }
    let rows: Vec<Vec<&str>> = fixture.lines().filter(|l| !l.starts_with('#')).map(|l| l.split('\t').collect()).collect();
    let start: i64 = rows[0][0].parse().unwrap();
    let end: i64 = rows[rows.len() - 1][0].parse().unwrap();
    // no other agent signed in, whatever this machine has
    super::super::allocation_route::given_others(Some(Vec::new()));
    let mut a = Allocation::new(events_dir(&state));
    let mut fc = Forecasting::new(&state);
    let mut cp = ClassPlan::default();
    let mut pp = PanePlan::new(&state);
    pp.frames = framed.then(Vec::new);
    let mut w = World::default();
    let (mut next, mut out) = (0, String::new());
    let mut now = start;
    while now <= end + STEP_S {
        while next < rows.len() && rows[next][0].parse::<i64>().unwrap() <= now {
            w.apply(&rows[next], start, &tx);
            next += 1;
        }
        w.refuse(now);
        let snap = w.snapshot(now, &tx);
        let held: IdMap<u64, Hold> = snap.panes.iter().map(|p| (p.sid, Hold { child: Some(!p.resting), timer: Some(false), helpers: false, focus: false, claude_pid: 0, typed_at: None })).collect();
        a.set_live(live, now);
        let mut lines = a.read_turns(&snap, &held);
        lines.extend(a.observe(&snap));
        lines.extend(a.record_more(&snap, &held));
        for l in fc.scan(&a.events, &snap.live, now).into_iter().flatten() {
            lines.push(("sched.forecast", l));
        }
        if let Some(view) = a.view.as_ref() {
            lines.extend(cp.scan(&snap.accounts, view, fc.last(), a.slope_f(), now));
        }
        if let Some(view) = a.view.take() {
            lines.extend(pp.scan(&mut a, &snap, &view, fc.last(), cp.last()));
            a.view = Some(view);
        }
        let (orders, acting, exec) = pp.execute(&mut a, &snap, &held, live, Person::default());
        lines.extend(exec);
        for (tag, line) in &lines {
            writeln!(out, "{now}\t{tag}\t{line}").unwrap();
        }
        for o in orders {
            writeln!(out, "{now}\torder\tsid={} from={} to={} noticed_at={:?} acting={acting}", o.sid, o.from, o.to, o.noticed_at).unwrap();
        }
        now += STEP_S;
    }
    let mut names = Vec::new();
    files(&state, &state, &mut names);
    names.sort();
    for n in names {
        writeln!(out, "== {}", n.display()).unwrap();
        out.push_str(&fs::read_to_string(state.join(&n)).unwrap_or_else(|_| "(binary)\n".into()));
    }
    super::super::allocation_route::given_others(None);
    let _ = fs::remove_dir_all(&root);
    (out, pp.frames.take().unwrap_or_default())
}

fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// One mode in a process of its own: the routing table the pass
/// publishes is process-wide.  When it reads otherwise the output is
/// kept in the temp directory for a diff.
fn check(mode: &str, (digest, count): (u64, usize)) {
    let text = run(&super::fixture_gen::day(SEED, START), mode == "live");
    let (d, n) = (fnv(&text), text.lines().count());
    let sched = text.lines().filter(|l| l.split('\t').nth(1).is_some_and(|t| t.starts_with("sched."))).count();
    println!("fixture {mode}: digest {d:016x}, {n} lines, {sched} sched.* lines");
    if (d, n) != (digest, count) {
        let keep = std::env::temp_dir().join(format!("marspot-sched-fixture-{mode}-{d:016x}.txt"));
        fs::write(&keep, &text).unwrap();
        panic!("{mode}: read {d:016x}/{n}, recorded {digest:016x}/{count}, kept at {}", keep.display());
    }
}

/// Another day named by `MARSPOT_TEST_SCHED_FIXTURE`, both modes, digests
/// printed for a comparison by hand; nothing to run when it is not set.
#[test]
fn allocation_fixture_named_day_prints_its_digests() {
    let Some(path) = std::env::var_os("MARSPOT_TEST_SCHED_FIXTURE") else { return };
    let path = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")).join(path);
    let fixture = fs::read_to_string(&path).unwrap();
    for live in [false, true] {
        let text = run(&fixture, live);
        println!("named day {} live={live}: digest {:016x}, {} lines", path.display(), fnv(&text), text.lines().count());
    }
}

#[test]
fn allocation_fixture_day_in_shadow_logs_and_writes_what_was_recorded() {
    check("shadow", SHADOW);
}

#[test]
fn allocation_fixture_day_live_logs_and_writes_what_was_recorded() {
    check("live", LIVE);
}
