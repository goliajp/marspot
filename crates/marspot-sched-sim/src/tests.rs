//! The collector on a small made-up state directory and record set,
//! written as real files in a temporary directory.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::collect::{Config, run};

/// 2026-11-27 01:00 UTC.
const T: i64 = 1_795_741_200;
const SESSION: &str = "0a76d287-c435-4cc2-b9e7-a68ffc000001";

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sched-sim-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn write(p: &Path, text: &str) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn iso(t: i64) -> String {
    let d = crate::words::ymd(t);
    let s = t.rem_euclid(86_400);
    format!("{}-{}-{}T{:02}:{:02}:{:02}.000Z", &d[..4], &d[4..6], &d[6..], s / 3600, s / 60 % 60, s % 60)
}

fn state(root: &Path) {
    let ev = |at: i64, sid: u32, kind: &str, prof: &str, detail: &str| format!("{at}\tclaude\t{sid}\t{kind}\t{prof}\tplain\t{detail}\n");
    let mut day = String::new();
    day += &ev(T, 7, "bound", "2", &format!("session={SESSION} cwd=/Users/someone/secret%20project"));
    day += &ev(T + 10, 7, "busy", "2", "");
    day += &ev(T + 300, 7, "used", "2", "model=claude-opus-5-5 in=10 cc5m=0 cc1h=0 cr=1000000 out=100000");
    day += &ev(T + 400, 0, "reading", "2", "week=0.5 fable=0.2 week_renews=1795800000 fable_renews=1795800000 open=1 measured_at=1");
    day += &ev(T + 500, 0, "reading", "2", "week=0.0 fable=0.0 week_renews=1796400000 fable_renews=1795800000 open=1 measured_at=2");
    day += &ev(T + 600, 7, "attend", "-", "hour=1795737600 keys=42 focus_s=900");
    day += &ev(T + 700, 7, "would_move", "2", "to=P3 why=waste acc=1:0:0");
    write(&root.join("plugins/claudecode/alloc_events/20261127.tsv"), &day);
    write(&root.join("usage/usage_samples/20261127.tsv"), &format!("collected_at\tagent\tprofile\twindow\tused\tlimit_or_pct\tresets_at\n{}\tclaude\t2\t7d\t50\tpct\t1795800000\n", T + 60));
    write(&root.join("helpers/events.log"), &format!("{0}\t{0}\t491\tstarted\tparent=7\tcaller=claude\tagent=claude\taccount=P2\tmodel=sonnet\tmode=auto\tisolation=host\tbudget=20\ttask=Tell nobody the SECRET plan\n", T * 1000 + 5));
}

fn records(root: &Path) {
    let reply = format!(
        r#"{{"type":"assistant","timestamp":"{}","sessionId":"{SESSION}","message":{{"id":"msg_1","model":"claude-opus-5-5","usage":{{"input_tokens":10,"cache_creation_input_tokens":0,"cache_read_input_tokens":1000000,"output_tokens":100000}},"content":[{{"type":"text","text":"the SECRET answer"}}]}}}}"#,
        iso(T + 120)
    );
    let ask = format!(r#"{{"type":"user","timestamp":"{}","message":{{"content":"what is the SECRET? \"quotaLimits\""}}}}"#, iso(T + 100));
    let refused = format!(r#"{{"type":"system","timestamp":"{}","quotaLimits":{{"status":"rejected","rateLimitType":"seven_day"}}}}"#, iso(T + 900));
    write(&root.join(format!("-Users-someone-secret-project/{SESSION}.jsonl")), &format!("{ask}\n{reply}\n{refused}\n"));
}

fn config(base: &Path, cap: u64) -> Config {
    Config {
        state: base.join("state"),
        claude: vec![base.join("projects")],
        codex: base.join("codex"),
        out: base.join("out"),
        cap,
        now: T + 2 * 86_400,
        limit: Duration::from_secs(60),
        threads: 2,
    }
}

#[test]
fn collect_writes_a_trace_of_times_and_counts_only() {
    let base = tmp("trace");
    state(&base.join("state"));
    records(&base.join("projects"));
    let rep = run(&config(&base, 200 << 20)).unwrap();
    let out = base.join("out");
    assert!(out.join("raw/20261127/plugins/claudecode/alloc_events/20261127.tsv").is_file());
    let trace = fs::read_to_string(out.join("trace/20261127.tsv")).unwrap();
    for word in ["SECRET", "someone", "project ", "task=", "/Users"] {
        assert!(!trace.contains(word), "{word} in the trace:\n{trace}");
    }
    let kinds: Vec<&str> = trace.lines().map(|l| l.split('\t').nth(1).unwrap()).collect();
    for k in ["pane", "turn", "use", "acct", "read", "renew", "attend", "helper", "refused"] {
        assert!(kinds.contains(&k), "no {k}: {kinds:?}");
    }
    assert!(!kinds.contains(&"would_move"), "kinds without a trace form are left out");
    let pane = trace.lines().find(|l| l.contains("\tpane\t")).unwrap();
    assert!(pane.ends_with(&format!("agent=claude sid=7 acct=P2 class=plain session={SESSION} proj=proj-01")), "{pane}");
    assert!(trace.contains("\trenew\tagent=claude acct=P2 kind=week seen_at="));
    assert!(trace.contains("\thelper\tid=491 state=started parent=7 agent=claude account=P2 model=sonnet mode=auto isolation=host budget=20\n"));
    assert!(trace.contains("\trefused\tsrc=records agent=claude session="), "a user message quoting the word is no refusal");
    assert_eq!(trace.matches("\trefused\t").count(), 1);
    assert_eq!(fs::read_to_string(out.join("projects.tsv")).unwrap(), "proj-01\t/Users/someone/secret project\n");
    // the two sources agree on the one hour of use
    assert_eq!((rep.vs_records.hours, rep.vs_records.within), (1, 1), "{:?}", rep.vs_records);
    assert_eq!(rep.pane_lines.lines, 0, "a pane's first line has no span to match");
    assert!(rep.vs_records.a_total > 0.0);
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn collect_keeps_copies_and_deletes_the_oldest_day_past_the_cap() {
    let base = tmp("cap");
    state(&base.join("state"));
    let older = base.join("state/plugins/claudecode/alloc_events/20261126.tsv");
    write(&older, &format!("{}\tclaude\t7\tbusy\t2\tplain\t\n", T - 86_400));
    run(&config(&base, 200 << 20)).unwrap();
    let out = base.join("out");
    assert!(out.join("trace/20261126.tsv").is_file());
    // a day file that grew is copied again; the state is only read
    let before = fs::read(&older).unwrap();
    write(&older, &format!("{}{}\tclaude\t7\trest\t2\tplain\t\n", String::from_utf8_lossy(&before), T - 86_000));
    run(&config(&base, 200 << 20)).unwrap();
    assert!(fs::read_to_string(out.join("raw/20261126/plugins/claudecode/alloc_events/20261126.tsv")).unwrap().contains("\trest\t"));
    let rep = run(&config(&base, 1)).unwrap();
    assert!(rep.deleted.first().is_some_and(|d| d == "20261126"), "{:?}", rep.deleted);
    assert!(!out.join("raw/20261126").exists() && !out.join("trace/20261126.tsv").exists());
    assert!(base.join("state/plugins/claudecode/alloc_events/20261126.tsv").is_file());
    fs::remove_dir_all(&base).unwrap();
}

/// A pane's lines are put on the session whose replies in each span sum
/// to them; a reply read after its span's line shows as one line short
/// and the next one over; inside the run the hours compare whole.
#[test]
fn panes_are_matched_to_sessions_by_tokens() {
    use crate::panes::{Replies, compare_runs, matches};
    use marspot_agent::types::{ModelId, Tokens};
    let tok = |out: u64| Tokens { output: out, ..Tokens::default() };
    let m = ModelId::new("claude-opus-5-5");
    let h = 3600;
    let mut replies = Replies::new();
    // the pane's session: a reply every 20 minutes for five hours
    replies.insert("a".into(), (0..15).map(|i| (T + 60 + i * 1200, m, tok(100 + i as u64))).collect());
    replies.insert("b".into(), vec![(T + 61, m, tok(7))]);
    let mut lines: Vec<(i64, String, Tokens)> = vec![(T, "claude-opus-5-5".into(), tok(0))];
    for i in 0..15 {
        lines.push((T + 300 + i * 1200, "claude-opus-5-5".into(), tok(100 + i as u64)));
    }
    // reply 5 read only after its line: line 5 is empty, line 6 has both
    lines[6].2 = tok(0);
    lines[7].2 = tok(105 + 106);
    let used = [("7".to_string(), lines)].into_iter().collect();
    let (found, n) = matches(&used, &replies);
    assert_eq!((n.lines, n.matched, n.fewer, n.more), (14, 13, 0, 1), "{n:?}");
    assert!(found["7"].iter().all(|(_, s)| s == "a"));
    let pts = |at: i64| crate::reconcile::hour_of(at);
    let mut log = std::collections::BTreeMap::new();
    let mut rec = std::collections::BTreeMap::new();
    for k in 1..4 {
        log.insert(("7".to_string(), pts(T) + k * h), 1.0);
        rec.insert(("a".to_string(), pts(T) + k * h), if k == 2 { 1.5 } else { 1.0 });
    }
    let c = compare_runs(&found, &log, &rec);
    assert_eq!((c.hours, c.within), (3, 2), "the hours strictly inside the run: {:?}", c.rows);
}
