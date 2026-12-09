//! Each replay subcommand prints whether the days of its span are whole,
//! through its own entry point on real files in a temporary directory.

use std::fs;
use std::path::{Path, PathBuf};

use crate::days::{Form, line};
use crate::words::{DAY, ymd};

/// A UTC midnight.
const D: i64 = 1_799_971_200;

struct Tmp(PathBuf);

impl Tmp {
    fn new(name: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("sched-sim-days-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let p = self.0.join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, text).unwrap();
        p
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// Event log day files for days D and D+2: D short of 5 gate lines, the
/// day between them without a file.
fn events_dir(t: &Tmp) -> PathBuf {
    let day0 = format!("{}\tclaude\t0\tdropped\t-\t-\tkind=gate lines=0000000005 bytes=000000000500\n{}\tclaude\t7\twould_move\t2\tplain\tto=P1 why=out\n", D + 100, D + 200);
    t.write(&format!("ev/{}.tsv", ymd(D)), &day0);
    t.write(&format!("ev/{}.tsv", ymd(D + 2 * DAY)), &format!("{}\tclaude\t7\tsession\t2\tplain\tsession=x\n", D + 2 * DAY + 50));
    t.0.join("ev")
}

fn no_file() -> String {
    format!("days(claude) INCOMPLETE: day={D} gate:5 day={} no_file (no_file: no day file, deleted or nothing was written that day", D + DAY)
}

fn first_line(out: &str) -> &str {
    out.lines().next().unwrap()
}

#[test]
fn sched_sim_rules_says_which_days_lack_rows_or_a_file() {
    let t = Tmp::new("rules");
    let dir = events_dir(&t);
    let out = crate::rules::cmd(&args(&[s(&dir)])).unwrap();
    assert!(out.starts_with(&no_file()), "{out}");
    let one = t.write("one/events.tsv", &(fs::read_to_string(dir.join(format!("{}.tsv", ymd(D)))).unwrap() + &fs::read_to_string(dir.join(format!("{}.tsv", ymd(D + 2 * DAY)))).unwrap()));
    let no_rows = format!("days(claude) INCOMPLETE: day={D} gate:5 day={} no_rows (no_rows: no line of that day", D + DAY);
    let out = crate::rules::cmd(&args(&[s(&one)])).unwrap();
    assert!(out.starts_with(&no_rows), "one file not named by day: {out}");
    let out = crate::rules::cmd(&args(&[s(&t.0.join("one"))])).unwrap();
    assert!(out.starts_with(&no_rows), "a directory without day files is read as rows: {out}");
    let out = crate::rules::cmd(&args(&[s(&dir), "--from", &(D + 2 * DAY).to_string()])).unwrap();
    assert_eq!(first_line(&out), "days(claude) complete: no rows dropped, every day of the span has its file", "the last day alone");
}

/// Read from the event log alone a day without a file is named but is
/// not short of anything; a span ending at a midnight does not reach
/// the next day; days past the last file are not named; a span after
/// the last row replays nothing.
#[test]
fn sched_sim_rules_bounds_the_span_by_the_day_files() {
    let t = Tmp::new("bounds");
    let dir = events_dir(&t);
    fs::remove_file(dir.join(format!("{}.tsv", ymd(D)))).unwrap();
    t.write(&format!("ev/{}.tsv", ymd(D)), &format!("{}\tclaude\t7\tsession\t2\tplain\tsession=x\n", D + 100));
    let out = crate::rules::cmd(&args(&[s(&dir)])).unwrap();
    assert!(first_line(&out).starts_with(&format!("days(claude) complete: no rows dropped; day={} no_file (no_file:", D + DAY)), "{out}");
    let out = crate::rules::cmd(&args(&[s(&dir), "--from", &D.to_string(), "--to", &(D + DAY).to_string()])).unwrap();
    assert_eq!(first_line(&out), "days(claude) complete: no rows dropped, every day of the span has its file", "ends at the midnight after D");
    let out = crate::rules::cmd(&args(&[s(&dir), "--from", &(D + 2 * DAY).to_string(), "--to", &(D + 30 * DAY).to_string()])).unwrap();
    assert_eq!(first_line(&out), "days(claude) complete: no rows dropped, every day of the span has its file", "clipped to the last file");
    let out = crate::rules::cmd(&args(&[s(&dir), "--from", &(D + 5 * DAY).to_string()])).unwrap();
    assert!(first_line(&out).starts_with("days(claude) NONE: nothing replayed"), "{out}");
}

#[test]
fn sched_sim_route_says_which_days_lack_rows_or_a_file() {
    let t = Tmp::new("route");
    let dir = events_dir(&t);
    let log = t.write("marspot.log", "2026-12-09T00:00:00.000Z\t1799971300000\tINFO\tshell\t742\t1719bf000\tsched.gate\tstep=shadow since=1 rolled=- route=19/20\n");
    let out = crate::route::cmd(&args(&[s(&dir), "--log", s(&log)])).unwrap();
    assert!(out.starts_with(&no_file()), "{out}");
}

/// The made-up stranding day with 7 gate lines dropped an hour in.
fn strand(t: &Tmp) -> PathBuf {
    let at = crate::strand_day::T0 + 3600;
    t.write("strand.tsv", &format!("{}{at}\tdropped\tagent=claude sid=0 kind=gate lines=0000000007 bytes=000000000700\n", crate::strand_day::text()))
}

fn strand_line() -> String {
    let day = (crate::strand_day::T0 + 3600).div_euclid(DAY) * DAY;
    format!("days(claude) INCOMPLETE: day={day} gate:7")
}

#[test]
fn sched_sim_demand_and_gen_check_say_whether_the_days_are_whole() {
    let t = Tmp::new("demand");
    let p = strand(&t);
    let (_, out) = crate::demand::cmd(&args(&[s(&p), "--seeds", "1"])).unwrap();
    assert!(out.lines().nth(1).unwrap().starts_with(&strand_line()), "{out}");
    let (_, out) = crate::genload::check_cmd(&args(&[s(&p), "--seeds", "1"]));
    assert!(out.lines().any(|l| l.starts_with(&strand_line())), "{out}");
}

#[test]
fn sched_sim_run_on_a_trace_says_whether_the_days_are_whole() {
    let t = Tmp::new("run");
    let p = readings(&t);
    let out = crate::run::run(&crate::run::parse(&args(&["--policy", "today", "--trace", s(&p)])).unwrap()).unwrap();
    assert_eq!(out.lines().nth(1).unwrap(), format!("days(claude) INCOMPLETE: day={} plan:3", D + DAY), "{out}");
}

/// Two accounts read every five minutes over 30 hours from 08:00 of day
/// D, pane 7 using Fable points on P1, and 3 plan lines dropped on the
/// second day.
fn readings(t: &Tmp) -> PathBuf {
    let (t0, r) = (D + 8 * 3600, D + 900_000);
    let mut l = vec![format!("{t0}\tacct\tagent=claude acct=P1 week_renews={r} fable_renews={r}"), format!("{t0}\tacct\tagent=claude acct=P2 week_renews={r} fable_renews={r}")];
    l.push(format!("{t0}\tpane\tagent=claude sid=7 acct=P1 class=fable"));
    for k in 0..=360 {
        let at = t0 + k * 300;
        let fable = 0.2 + k as f64 * 0.001;
        l.push(format!("{at}\tread\tagent=claude sid=0 acct=P1 week={} fable={fable} week_renews={r} fable_renews={r} open=1 measured_at={at}", 0.1 + k as f64 * 0.0005));
        l.push(format!("{at}\tread\tagent=claude sid=0 acct=P2 week=0.3 fable=0.4 week_renews={r} fable_renews={r} open=1 measured_at={at}"));
        if k < 360 {
            l.push(format!("{at}\tuse\tagent=claude sid=7 acct=P1 class=fable pts=0.05"));
        }
    }
    l.push(format!("{}\tdropped\tagent=claude sid=0 kind=plan lines=0000000003 bytes=000000000300", D + DAY + 600));
    l.sort_by_key(|x| x.split('\t').next().and_then(|t| t.parse::<i64>().ok()));
    t.write("trace/readings.tsv", &(l.join("\n") + "\n"))
}

#[test]
fn sched_sim_calibrate_and_pane_say_whether_the_days_are_whole() {
    let t = Tmp::new("calibrate");
    let p = readings(&t);
    let want = format!("days(claude) INCOMPLETE: day={} plan:3", D + DAY);
    let (_, out) = crate::calibrate::cmd(&args(&[s(&p)])).unwrap();
    assert_eq!(out.lines().nth(1).unwrap(), want, "{out}");
    let dir = t.0.join("trace");
    let (_, out) = crate::calibrate::cmd(&args(&[s(&dir)])).unwrap();
    assert_eq!(out.lines().nth(1).unwrap(), want, "a trace directory is rows too: {out}");
    let out = crate::pane::cmd(&args(&[s(&p), "--sid", "7", "--from", &(D + 9 * 3600).to_string(), "--to", &(D + 20 * 3600).to_string()])).unwrap();
    assert_eq!(out.lines().nth(1).unwrap(), "days(claude) complete: no rows dropped, every day of the span has rows of the event log", "the first day alone: {out}");
    let ev = events_dir(&t);
    let to = (D + 30 * 3600).to_string();
    let (_, out) = crate::calibrate::cmd(&args(&[s(&p), "--to", &to, "--beside", s(&ev)])).unwrap();
    assert!(out.starts_with("days(claude) INCOMPLETE: day="), "{out}");
    assert!(first_line(&out).contains(" no_file"), "the event log's files are listed: {out}");
}

/// A trace's rows from the usage feed, the resets, the helpers' use or
/// renewals are not the event log's.  A day without the event log's
/// rows is short of the record only when something happened on it.
#[test]
fn sched_sim_days_count_only_the_event_logs_rows_of_a_trace() {
    let text = format!("{D}\tread\tagent=claude acct=P1 week=0.1\n{}\tread\tsrc=feed agent=claude acct=P1 used=10\n{}\treset\tagent=claude acct=P1\n{}\trefused\tagent=claude src=log\n", D + DAY, D + DAY + 5, D + 2 * DAY);
    let got = line(&[Path::new("trace.tsv")], &text, Form::Trace, Some("claude"), (i64::MIN, i64::MAX));
    assert!(got.starts_with(&format!("days(claude) complete: no rows dropped; day={} quiet (read from rows alone", D + DAY)), "{got}");
    assert_eq!(line(&[Path::new("x")], "", Form::Trace, None, (i64::MIN, i64::MAX)), "days(claude) UNKNOWN: no rows read");
    let after = line(&[Path::new("trace.tsv")], &text, Form::Trace, Some("claude"), (D + 3 * DAY, i64::MAX));
    assert!(after.starts_with("days(claude) NONE: nothing replayed"), "{after}");
}

/// A helper's use from the Claude session records, a renewal stamped on
/// an earlier day and a rise of the usage feed show activity, not the
/// event log: such a day without the log's rows is `no_rows`.
#[test]
fn sched_sim_days_helper_use_shows_activity_not_the_event_log() {
    let mut l = vec![format!("{}\tturn\tagent=claude sid=7 acct=P1 state=busy", D + 60)];
    l.push(format!("{}\trenew\tagent=claude acct=P1 kind=week seen_at={}", D + DAY + 30, D + 2 * DAY + 70));
    l.push(format!("{}\tuse\tagent=claude sid=9 acct=P1 class=other pts=0.4100", D + DAY + 300));
    l.push(format!("{}\tread\tagent=claude sid=0 acct=P1 week=0.2", D + 2 * DAY + 70));
    l.push(format!("{}\tread\tsrc=feed agent=claude acct=P1 window=1 used=10", D + 2 * DAY + 80));
    l.push(format!("{}\tread\tsrc=feed agent=claude acct=P1 window=1 used=10", D + 3 * DAY + 80));
    l.push(format!("{}\tread\tsrc=feed agent=claude acct=P1 window=1 used=12", D + 4 * DAY + 80));
    l.push(format!("{}\trefused\tsrc=records agent=claude session=s limit=week", D + 5 * DAY + 80));
    l.push(format!("{}\tturn\tagent=claude sid=7 acct=P1 state=rest", D + 6 * DAY + 60));
    let text = l.join("\n") + "\n";
    let got = line(&[Path::new("trace.tsv")], &text, Form::Trace, None, (i64::MIN, i64::MAX));
    let want = format!("days(claude) INCOMPLETE: day={} no_rows day={} quiet day={} no_rows day={} no_rows (read from rows alone", D + DAY, D + 3 * DAY, D + 4 * DAY, D + 5 * DAY);
    assert!(got.starts_with(&want), "{got}");
    let first = line(&[Path::new("trace.tsv")], &text, Form::Trace, None, (D, D + DAY));
    assert_eq!(first, "days(claude) complete: no rows dropped, every day of the span has rows of the event log", "ends at the midnight after D");
}

/// A Codex session's reading from its records shows activity: a day with
/// it and no row of the event log is `no_rows`.
#[test]
fn sched_sim_days_a_codex_records_reading_shows_activity() {
    let mut l = vec![format!("{}\tturn\tagent=codex sid=3 acct=P2 state=busy", D + 60)];
    l.push(format!("{}\tread\tsrc=codex_records agent=codex acct=P2 week=0.3", D + DAY + 90));
    l.push(format!("{}\tturn\tagent=codex sid=3 acct=P2 state=rest", D + 2 * DAY + 60));
    let text = l.join("\n") + "\n";
    let got = line(&[Path::new("trace.tsv")], &text, Form::Trace, Some("codex"), (i64::MIN, i64::MAX));
    assert!(got.starts_with(&format!("days(codex) INCOMPLETE: day={} no_rows (read from rows alone", D + DAY)), "{got}");
}
