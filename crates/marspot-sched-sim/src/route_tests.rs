use super::*;

fn log(ms: i64, tag: &str, msg: &str) -> String {
    format!("2026-12-09T00:00:00.000Z\t{ms}\tINFO\tshell\t742\t1719bf000\t{tag}\t{msg}\n")
}

fn fixture() -> (String, Vec<String>) {
    let events = "\
1000100\tclaude\t0\trouted\t8\tplain\tfor=helper today=P8 last=0 short=0 did=start
1000200\tclaude\t479\trouted\t10\tfable\tfor=refused today=P8 last=0 short=1 did=move
1000300\tclaude\t483\trouted\t5\tplain\tfor=badge today=P4 last=0 short=0 did=move
1000250\tcodex\t9\trouted\t2\tplain\tfor=helper today=P2 last=0 short=0 did=start
1000150\tclaude\t7\tmoved\t3\tplain\tfrom=P2 why=out
"
    .to_string();
    let a = [
        log(999_000_000, "sched.gate", "step=shadow since=1 rolled=- route=19/20"),
        log(1_000_050_000, "sched.gate.advance", "step=a from=shadow since=1000050 rolled=- route=20/20"),
        log(1_000_100_400, "sched.route.shadow", "kind=helper class=plain today=P8 table=P8 room=34.18>33.31 priced=P10 agent=claude others=-"),
        log(1_000_199_500, "sched.route.shadow", "kind=refused sid=480 class=fable today=P8 table=P10 room=1>0 priced=P10"),
        log(1_000_199_510, "sched.route.shadow", "kind=refused sid=479 class=fable today=P8 table=P8 room=50.00>-37.77 short=1 priced=P10"),
        log(1_000_230_000, "sched.route.shadow", "kind=badge sid=483 class=plain today=P4 table=P5 room=2>1 priced=P5"),
        log(1_000_400_000, "sched.gate.capped", "max=b by=setting held=0 step=a since=1000050"),
    ];
    // two logs, the current one given before the rotated one
    (events, vec![a[3..].concat(), a[..3].concat()])
}

#[test]
fn sched_sim_route_sets_each_live_placement_against_its_shadow_line() {
    let (events, logs) = fixture();
    let r = report(&events, &logs, (i64::MIN, i64::MAX));
    assert!(r.contains("at=1000100 helper to=P8 today=P8 last=0 short=0 did=start shadow=2026-12-09T00:00:00.000Z table=P8 agree"), "{r}");
    assert!(r.contains("at=1000200 refused sid=479 to=P10 today=P8 last=0 short=1 did=move shadow=2026-12-09T00:00:00.000Z table=P8 mismatched"), "the pane's own line, not sid 480's: {r}");
    assert!(r.contains("at=1000300 badge sid=483 to=P5 today=P4 last=0 short=0 did=move shadow=none"), "a line 70 s earlier is out of the window: {r}");
    assert!(r.ends_with("placements=3 agree=1 mismatched=1 no_shadow=1\n"), "codex lines and other kinds are not placements: {r}");
    assert!(r.contains("ladder before range: no line"), "{r}");
    assert!(r.contains("ladder steps seen in range: a,shadow"), "{r}");
    let (shadow, a) = (r.find(" sched.gate step=shadow").expect("the first step"), r.find(" sched.gate.advance step=a").expect("the advance"));
    assert!(shadow < a, "in time order across the logs: {r}");
}

#[test]
fn sched_sim_route_says_plainly_when_nothing_was_placed_live() {
    let (events, logs) = fixture();
    let r = report(&events, &logs, (1_000_350, 1_000_500));
    assert!(r.starts_with("range: from=1000350 to=1000500\n"), "{r}");
    assert!(r.contains("ladder before range: step=a"), "{r}");
    assert!(r.contains("ladder lines in range: 1"), "{r}");
    assert!(r.contains("ladder steps seen in range: a\n"), "{r}");
    assert!(r.contains("no live placement (routed fact) in range"), "{r}");
    assert!(r.ends_with("placements=0 agree=0 mismatched=0 no_shadow=0\n"), "{r}");
}

fn helper_line(ms: i64, to: u8) -> String {
    log(ms, "sched.route.shadow", &format!("kind=helper class=plain today=P{to} table=P{to} room=1>0 priced=P{to} agent=claude others=-"))
}

fn helper_line_at(ms: i64, to: u8, at: i64) -> String {
    log(ms, "sched.route.shadow", &format!("kind=helper class=plain today=P{to} table=P{to} room=1>0 priced=P{to} agent=claude others=- at={at}"))
}

#[test]
fn sched_sim_route_pairs_a_helper_with_the_line_of_its_own_at() {
    let events = "\
1000100\tclaude\t0\trouted\t8\tplain\tfor=helper today=P8 last=0 short=0 did=start
1000101\tclaude\t0\trouted\t5\tplain\tfor=helper today=P5 last=0 short=0 did=start
";
    // a pick the caller did not act on just before, and the second
    // helper's line logged before the first's, which waited on the lock
    let logs = vec![helper_line_at(1_000_099_600, 3, 1_000_099) + &helper_line_at(1_000_101_500, 5, 1_000_101) + &helper_line_at(1_000_102_000, 8, 1_000_100)];
    let r = report(events, &logs, (i64::MIN, i64::MAX));
    assert!(r.contains("at=1000100 helper to=P8 today=P8 last=0 short=0 did=start shadow=2026-12-09T00:00:00.000Z table=P8 agree"), "{r}");
    assert!(r.contains("at=1000101 helper to=P5 today=P5 last=0 short=0 did=start shadow=2026-12-09T00:00:00.000Z table=P5 agree"), "{r}");
    assert!(r.ends_with("placements=2 agree=2 mismatched=0 no_shadow=0\n"), "{r}");
}

#[test]
fn sched_sim_route_pairs_a_helper_without_at_with_its_own_line_past_a_decoy() {
    // another pick's line 0.4 s before the fact's second, the helper's
    // own logged after the feeds and the lock, 2.5 s into it
    let events = "1000100\tclaude\t0\trouted\t8\tplain\tfor=helper today=P8 last=0 short=0 did=start\n";
    let logs = vec![helper_line(1_000_099_600, 3) + &helper_line(1_000_102_500, 8)];
    let r = report(events, &logs, (i64::MIN, i64::MAX));
    assert!(r.contains("at=1000100 helper to=P8") && r.contains("table=P8 agree"), "{r}");
    assert!(r.ends_with("placements=1 agree=1 mismatched=0 no_shadow=0\n"), "{r}");
}

#[test]
fn sched_sim_route_pairs_two_close_helpers_each_with_its_own_line() {
    let events = "\
1000100\tclaude\t0\trouted\t8\tplain\tfor=helper today=P8 last=0 short=0 did=start
1000103\tclaude\t0\trouted\t5\tplain\tfor=helper today=P5 last=0 short=0 did=start
";
    // the first waited on the lock past the second's start: A's line at
    // 103.2 is nearer to B's mid-second than B's own line, and is taken
    // by A first
    let logs = vec![helper_line(1_000_103_200, 8) + &helper_line(1_000_103_900, 5)];
    let r = report(events, &logs, (i64::MIN, i64::MAX));
    assert!(r.ends_with("placements=2 agree=2 mismatched=0 no_shadow=0\n"), "each line paired once, with its own: {r}");
}

fn line_at_seq(ms: i64, to: u8, at: i64, seq: u64) -> String {
    log(ms, "sched.route.shadow", &format!("kind=helper class=plain today=P{to} table=P{to} room=1>0 priced=P{to} agent=claude others=- at={at} seq={seq}"))
}

#[test]
fn sched_sim_route_pairs_a_helper_by_seq_past_a_declined_pick_in_its_second() {
    // a pick the caller declined logged first in the same second, then
    // the accepted one; each line names a different account
    let events = "1000100\tclaude\t0\trouted\t8\tplain\tfor=helper today=P8 last=0 short=0 did=start seq=5\n";
    let logs = vec![line_at_seq(1_000_100_200, 3, 1_000_100, 4) + &line_at_seq(1_000_100_300, 8, 1_000_100, 5)];
    let r = report(events, &logs, (i64::MIN, i64::MAX));
    assert!(r.contains("at=1000100 helper to=P8 today=P8 last=0 short=0 did=start seq=5 shadow=2026-12-09T00:00:00.000Z table=P8 agree"), "{r}");
    assert!(r.ends_with("placements=1 agree=1 mismatched=0 no_shadow=0\n"), "{r}");
}

#[test]
fn sched_sim_route_pairs_a_pane_by_sid_and_at_among_its_lines_of_adjacent_seconds() {
    // a fact and lines with at= and no seq=: the pane's own line is the
    // middle one of three of its sid, and another sid shares its second
    let events = "1000100\tclaude\t7\trouted\t5\tplain\tfor=refused today=P2 last=0 short=0 did=move\n";
    let pane = |ms: i64, sid: u64, to: u8, at: i64| log(ms, "sched.route.shadow", &format!("kind=refused sid={sid} class=plain today=P2 table=P{to} room=1>0 priced=P{to} at={at}"));
    let logs = vec![pane(1_000_099_900, 7, 3, 1_000_099) + &pane(1_000_100_050, 8, 4, 1_000_100) + &pane(1_000_100_400, 7, 5, 1_000_100) + &pane(1_000_101_100, 7, 6, 1_000_101)];
    let r = report(events, &logs, (i64::MIN, i64::MAX));
    assert!(r.contains("at=1000100 refused sid=7 to=P5") && r.contains("table=P5 agree"), "{r}");
    assert!(r.ends_with("placements=1 agree=1 mismatched=0 no_shadow=0\n"), "{r}");
}

#[test]
fn sched_sim_route_never_pairs_a_fact_with_seq_by_time_or_with_another_second() {
    // the only lines: one of the next second with the same seq, and one
    // without at= inside the time reach
    let events = "1000100\tclaude\t0\trouted\t8\tplain\tfor=helper today=P8 last=0 short=0 did=start seq=3\n";
    let logs = vec![helper_line(1_000_100_500, 8) + &line_at_seq(1_000_101_100, 8, 1_000_101, 3)];
    let r = report(events, &logs, (i64::MIN, i64::MAX));
    assert!(r.contains("seq=3 shadow=none"), "{r}");
    assert!(r.ends_with("placements=1 agree=0 mismatched=0 no_shadow=1\n"), "{r}");
}

#[test]
fn sched_sim_route_refuses_a_packed_log_and_no_log() {
    let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let e = cmd(&args(&["/nonexistent", "--log", "marspot.1.log.gz"])).unwrap_err();
    assert!(e.contains("gunzip -c marspot.1.log.gz"), "{e}");
    assert!(cmd(&args(&["/nonexistent"])).unwrap_err().starts_with("usage:"));
}
