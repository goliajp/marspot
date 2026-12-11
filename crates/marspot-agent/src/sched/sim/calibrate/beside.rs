//! C2 on record: today's rule run beside the record (`sim::shadow`)
//! over C2's span, the panes where the record put them, the feed and
//! each pane's use as the shell read them.  At every decision the shell
//! logged, the run's decision and inputs are set against the logged
//! ones field by field; what the main thread would carry out is set
//! against the moves the record has (`exec`).

use std::collections::BTreeMap;

use super::cut::{self, Cut};
use super::{cascade, differ, live};
use crate::quota::replay::Why;
use crate::sched::drive::clock::counts_today;
use crate::sched::sim::script::WEEK_S;
use crate::sched::sim::shadow::{self, Shadow};
use crate::sched::sim::trace::get;
use crate::sched::sim::{Config, Kind, Outcome};

/// One logged decision the run decided otherwise.
pub struct Otherwise {
    pub at: i64,
    pub sid: u64,
    /// The shell's `P<n>(why)` and the run's.
    pub shell: String,
    pub sim: String,
    /// The groups of inputs that alone turn the shell's decision into the run's.
    pub by: Vec<&'static str>,
    pub differ: Vec<String>,
    pub lines: (String, String),
}

/// What the main thread would carry out: from when, pane, to, why.
pub type Carry = (i64, u64, u8, String);

pub struct Beside {
    pub span: (i64, i64),
    pub looked: usize,
    pub same: usize,
    pub not_looked: Vec<(i64, u64)>,
    /// Per input field: logged decisions it differs at, and the first.
    pub fields: BTreeMap<String, (usize, i64, u64)>,
    pub otherwise: Vec<Otherwise>,
    /// Each move the main thread would carry out, once while it stands.
    pub carries: Vec<Carry>,
}

/// The simulated look `got` makes the move the shell logged onto `to` for `why`.
pub(super) fn same_move(got: &str, to: u8, why: &str) -> bool {
    get(got, "to").and_then(|v| v.strip_prefix(&format!("P{to}("))?.strip_suffix(')')).is_some_and(|w| w == why || Why::from_word(w).is_some_and(|y| y.same_move(why)))
}

/// What the record's moves of today's rule give the shadow run.
fn counts(all: &[(i64, &str, &str)], agent: &str, origin: i64) -> (Vec<i64>, Vec<i64>, Vec<(i64, u64)>) {
    let (mut day, mut band, mut resting) = (Vec::new(), Vec::new(), Vec::new());
    for r in all.iter().filter(|r| r.1 == "move" && get(r.2, "agent") == Some(agent) && get(r.2, "by") == Some("rule")) {
        let (Some(why), Some(sid)) = (get(r.2, "why"), get(r.2, "sid").and_then(|x| x.parse::<u64>().ok())) else { continue };
        let t = r.0 - origin;
        if counts_today(why) {
            day.push(t);
        }
        if matches!(why, "plan" | "rescue" | "u_out" | "waste" | "lapse") || why.starts_with("lapse-") {
            band.push(t);
        }
        if why != "out" {
            resting.push((t, sid));
        }
    }
    resting.sort_unstable();
    (day, band, resting)
}

/// The shadow run's inputs over `c`.
fn shadow_of(c: &Cut, all: &[(i64, &str, &str)], events: &str, logs: &[live::Logged<'_>]) -> Shadow {
    let (day, band, resting) = counts(all, &c.agent, c.origin);
    let mut looks: Vec<(i64, u64)> = logs.iter().map(|l| (l.0 - c.origin, l.1)).collect();
    looks.sort_unstable();
    looks.dedup();
    let mut readings: BTreeMap<u8, Vec<shadow::Reading>> = BTreeMap::new();
    for r in &c.readings {
        // the shell reads an unknown renewal as a week from the scan
        readings.entry(r.acct).or_default().push(((r.row - c.origin).max(0), r.week, r.fable, r.renews.unwrap_or(r.row + WEEK_S) - c.origin, r.open));
    }
    readings.values_mut().for_each(|v| v.sort_by_key(|r| r.0));
    let kappas = live::kappas(events, &c.agent, c.origin);
    let uses = live::uses(events, &c.agent, c.origin);
    let classes = live::classes(events, &c.agent, c.origin);
    let refusals = live::refusals(events, &c.agent, c.origin);
    Shadow { looks, day, band, resting, readings, kappas, uses, classes, refusals, lives: lives(all, &c.agent, c.origin), gone: live::bound(events, &c.agent, c.origin, true), binds: live::bound(events, &c.agent, c.origin, false), restarts: live::restarts(events, &c.agent, c.origin), marks: live::marks(events, &c.agent, c.origin), contexts: live::contexts(events, &c.agent, c.origin) }
}

/// Each pane the record places: from its first row to its end row.
fn lives(all: &[(i64, &str, &str)], agent: &str, origin: i64) -> BTreeMap<u64, (i64, i64)> {
    let mut out: BTreeMap<u64, (i64, i64)> = BTreeMap::new();
    for r in all.iter().filter(|r| r.1 == "pane" && get(r.2, "agent") == Some(agent)) {
        let Some(sid) = get(r.2, "sid").and_then(|x| x.parse::<u64>().ok()).filter(|s| *s != 0) else { continue };
        let l = out.entry(sid).or_insert((r.0 - origin, i64::MAX));
        if get(r.2, "end") == Some("1") {
            l.1 = r.0 - origin;
        } else if l.1 != i64::MAX {
            // bound again after an end: alive again from here
            l.1 = i64::MAX;
        }
    }
    out
}

fn run_beside(c: &Cut, sh: &Shadow) -> Outcome {
    let mut cfg = Config::new(&c.script, Kind::Today, "calibrate", 0);
    cfg.warmup = 0;
    cfg.probes = &c.probes;
    cfg.feeds = &c.feeds;
    cfg.rebinds = &c.rebinds;
    cfg.sets = &c.sets;
    cfg.before = Some(&c.before);
    cfg.moves = &c.moves;
    cfg.shadow = Some(sh);
    crate::sched::sim::run(&cfg)
}

/// The main thread's moves of the run, each once: a move it would carry
/// out stands from the pass it first comes until the record moves the
/// pane or the pass carries it elsewhere.
fn carries(o: &Outcome, origin: i64) -> Vec<Carry> {
    let mut standing: BTreeMap<u64, u8> = BTreeMap::new();
    let mut out = Vec::new();
    for l in &o.log {
        let sid = get(&l.2, "sid").and_then(|x| x.parse::<u64>().ok());
        let to = get(&l.2, "to").and_then(|x| x.parse::<u8>().ok());
        let (Some(sid), Some(to)) = (sid, to) else { continue };
        match l.1 {
            "sim.actual" => {
                standing.remove(&sid);
            }
            "sim.carry" if standing.get(&sid) != Some(&to) => {
                standing.insert(sid, to);
                out.push((l.0 + origin, sid, to, get(&l.2, "why").unwrap_or("-").to_string()));
            }
            _ => {}
        }
    }
    out
}

/// Today's rule beside the record over `text` cut to [first reading, `t1`].
pub fn beside(text: &str, events: &str, t1: i64) -> Result<Beside, String> {
    let all = crate::sched::sim::trace::rows(text);
    let c = cut::cut(text, None, Some(t1))?;
    let logs = live::decisions(events, &c.agent, (c.from, c.to));
    let sh = shadow_of(&c, &all, events, &logs);
    let o = run_beside(&c, &sh);
    let sim: BTreeMap<(i64, u64), &str> = o.log.iter().filter(|l| l.1 == "sim.look").filter_map(|l| Some(((l.0 + c.origin, get(&l.2, "sid")?.parse().ok()?), l.2.as_str()))).collect();
    let tables: BTreeMap<i64, &str> = o.log.iter().filter(|l| l.1 == "sim.table").map(|l| (l.0 + c.origin, l.2.as_str())).collect();
    let standing = cascade::Standing::new(events, &c.agent);
    let mut b = Beside { span: (c.from, c.to), looked: 0, same: 0, not_looked: Vec::new(), fields: BTreeMap::new(), otherwise: Vec::new(), carries: carries(&o, c.origin) };
    for (t, sid, to, why, line) in &logs {
        let Some(got) = sim.get(&(*t, *sid)) else {
            b.not_looked.push((*t, *sid));
            continue;
        };
        b.looked += 1;
        let want = format!("P{to}({why})");
        let agree = same_move(got, *to, why);
        b.same += usize::from(agree);
        let differ = differ::differ(line, got);
        for d in &differ {
            b.fields.entry(d.clone()).or_insert((0, *t, *sid)).0 += 1;
        }
        if !agree {
            let sim = get(got, "to").unwrap_or("-").to_string();
            let cascade = tables.get(t).is_some_and(|table| cascade::follows(got, table, *sid, *t, (*to, why), &standing));
            let by = if cascade { vec!["scan"] } else { differ::attribute(line, got) };
            b.otherwise.push(Otherwise { at: *t, sid: *sid, shell: want, sim, by, differ, lines: (line.to_string(), got.to_string()) });
        }
    }
    Ok(b)
}

/// The report of `beside`, every difference listed; `lines`: with both
/// inputs lines of each.
pub fn report(text: &str, events: &str, t1: i64, lines: bool) -> Result<String, String> {
    Ok(report_of(&beside(text, events, t1)?, lines))
}

/// The report of `b`.
pub fn report_of(b: &Beside, lines: bool) -> String {
    use std::fmt::Write;
    let mut s = format!("beside the record {}..{}: {} logged decisions looked at, {} decided alike\n", b.span.0, b.span.1, b.looked, b.same);
    for (k, (count, t, sid)) in &b.fields {
        let _ = writeln!(s, "  input {k}: differs at {count} of {} (first at={t} sid={sid})", b.looked);
    }
    let mut causes: BTreeMap<&str, usize> = BTreeMap::new();
    b.otherwise.iter().flat_map(|o| &o.by).for_each(|g| *causes.entry(g).or_default() += 1);
    let causes: Vec<String> = causes.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let _ = writeln!(s, "  decided otherwise: {}, turned alone by: {}", b.otherwise.len(), causes.join(" "));
    for (t, sid) in &b.not_looked {
        let _ = writeln!(s, "  not looked at={t} sid={sid}");
    }
    for o in &b.otherwise {
        let by = if o.by.is_empty() { "several together".to_string() } else { o.by.join(",") };
        let _ = writeln!(s, "  decides otherwise at={} sid={} shell=to={} sim={} turned by: {by}; inputs differ in: {}", o.at, o.sid, o.shell, o.sim, o.differ.join(","));
        if lines {
            let _ = writeln!(s, "    shell: {}\n    sim:   {}", o.lines.0, o.lines.1);
        }
    }
    let _ = writeln!(s, "the main thread beside the record would carry out {} moves", b.carries.len());
    for (t, sid, to, why) in &b.carries {
        let _ = writeln!(s, "  carried at={t} sid={sid} to={to} why={why}");
    }
    s
}
