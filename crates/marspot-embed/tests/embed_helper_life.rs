//! Helpers over the host's caps, past their budget, and ended while the
//! host was away.

mod support;

use std::time::{Duration, Instant};

use support::{Sandbox, kill9_gone};

fn helper(h: &mut support::Host, cmd: &str, sb: &Sandbox, tag: &str) -> u64 {
    let a = h.cmd(&format!("{cmd} host {} {tag} task {tag}", sb.work().display()));
    a.strip_prefix(&format!("ok {} ", cmd.split(' ').next().unwrap())).unwrap_or_else(|| panic!("{a}")).trim().parse().unwrap()
}

fn working(id: u64) -> String {
    format!("HelperState {{ h: HelperId({id}), state: Working")
}

/// RFC 4.4: a helper under the host whose process went away while no
/// host was open is reported ended on the next open, from what it left
/// on disk, and the end is written to the events log.
#[test]
fn embed_helpers_that_ended_while_the_host_was_away_end_on_the_next_open() {
    let sb = Sandbox::new();
    let mut h = sb.host();
    std::fs::write(sb.hold(), "").unwrap();
    let mark = h.mark();
    let (a, b) = (helper(&mut h, "helper", &sb, "ta"), helper(&mut h, "helper", &sb, "tb"));
    for id in [a, b] {
        h.wait_from(mark, 20, |l| l.contains(&working(id)));
    }
    // Working is reported once the agent's command is typed, before the
    // agent runs: wait for both to have started, so both are killed here
    let deadline = Instant::now() + Duration::from_secs(20);
    while sb.logged("start").len() < 2 {
        assert!(Instant::now() < deadline, "the agents never started: {:?}", sb.logged("start"));
        std::thread::sleep(Duration::from_millis(20));
    }
    h.kill9();
    // each process gone before the next open, as when the host was away:
    // a session process still exiting would be attached to and then end
    for id in [a, b] {
        kill9_gone(sb.l3_pid(id));
    }
    for l in sb.logged("start") {
        kill9_gone(l.split('\t').nth(1).unwrap().parse().unwrap());
    }
    std::fs::write(sb.state().join(format!("helpers/{b}/result.md")), "left behind").unwrap();
    std::fs::remove_file(sb.hold()).unwrap();

    let mut h = sb.host();
    let mark = h.mark();
    let ea = h.wait_from(mark, 10, |l| l.contains(&format!("HelperEnded {{ h: HelperId({a}), why: Lost")));
    assert!(ea.contains("result: None") && ea.contains("tag: Some(\"ta\")"), "{ea}");
    let eb = h.wait_from(mark, 10, |l| l.contains(&format!("HelperEnded {{ h: HelperId({b}), why: Done")));
    assert!(eb.contains("result: Some(\"left behind\")") && eb.contains("tag: Some(\"tb\")"), "{eb}");
    let log = std::fs::read_to_string(sb.state().join("events.log")).unwrap();
    assert!(log.contains(&format!("\thelper-end\t{a}\tLost\n")) && log.contains(&format!("\thelper-end\t{b}\tDone\n")), "{log}");
    for id in [a, b] {
        assert!(!sb.state().join(format!("embed/sessions/{id}.json")).exists(), "no record left");
        assert!(sb.state().join(format!("helpers/{id}/ended")).exists(), "the end is stamped for the sweep");
    }
    assert_eq!(h.cmd("helpers").trim_end(), "ok helpers");
}

/// Over the running cap a helper waits in the queue and starts when a
/// place comes free; over the queue it is refused; and helpers count
/// towards the sessions a host may hold.
#[test]
fn embed_a_helper_over_the_running_cap_waits_and_helpers_hold_session_places() {
    let mut sb = Sandbox::new();
    sb.extra_env.push(("EMBED_HOST_LIMITS".into(), "3,1,1".into()));
    let mut h = sb.host();
    std::fs::write(sb.hold(), "").unwrap();
    let a = helper(&mut h, "helper", &sb, "ta");
    h.wait_line(20, |l| l.contains(&working(a)));
    let b = helper(&mut h, "helper", &sb, "tb");
    h.wait_line(10, |l| l.contains(&format!("HelperState {{ h: HelperId({b}), state: Queued, tag: Some(\"tb\")")));
    let c = h.cmd(&format!("helper host {} tc task tc", sb.work().display()));
    assert!(c.starts_with("err helper") && c.contains("Queue is at its limit of 1"), "{c}");
    let listed = h.cmd("helpers");
    assert!(listed.contains(&format!("{b}:Host:Queued")), "{listed}");
    // a running and b queued hold two of the three places
    let w1 = h.start(&sb, "w1");
    h.wait_state(w1, "AwaitingInput", 20);
    let w = h.cmd(&format!("start w2 {} 1 1 p", sb.work().display()));
    assert!(w.starts_with("err start") && w.contains("Sessions is at its limit of 3"), "{w}");

    assert!(h.cmd(&format!("hstop {a}")).starts_with("ok hstop"));
    h.wait_line(10, |l| l.contains(&format!("HelperEnded {{ h: HelperId({a}), why: Stopped")));
    h.wait_line(20, |l| l.contains(&working(b)));
    std::fs::remove_file(sb.hold()).unwrap();
}

/// A helper's budget ends it when it runs out, with no timer but the
/// deadline the watch thread waits for.
#[test]
fn embed_a_helper_past_its_budget_is_ended() {
    let sb = Sandbox::new();
    let mut h = sb.host();
    std::fs::write(sb.hold(), "").unwrap();
    let a = helper(&mut h, "helperb 1500", &sb, "ta");
    // the budget counts from the start, whether or not its agent is up
    // by then: on a loaded machine the shell alone may take longer
    h.wait_line(20, |l| l.contains(&format!("HelperState {{ h: HelperId({a}), state: Starting")));
    let ended = h.wait_line(15, |l| l.contains(&format!("HelperEnded {{ h: HelperId({a}), why: Budget")));
    assert!(ended.contains("tag: Some(\"ta\")"), "{ended}");
    std::fs::remove_file(sb.hold()).unwrap();
}

/// A helper starts on its task, so its agent registered but with no
/// transcript yet has not begun: it reads Starting, never AwaitingInput
/// on its way to Working.
#[test]
fn embed_a_registered_helper_with_no_transcript_is_still_starting() {
    let mut sb = Sandbox::new();
    let late = sb.dir.join("late-transcript");
    sb.extra_env.push(("FAKE_EMBED_LATE_TRANSCRIPT".into(), late.to_string_lossy().into_owned()));
    let mut h = sb.host();
    let w1 = h.start(&sb, "w1");
    h.wait_state(w1, "AwaitingInput", 20);
    std::fs::write(&late, "").unwrap();
    let a = helper(&mut h, "helper", &sb, "ta");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while sb.logged("gated").is_empty() {
        assert!(std::time::Instant::now() < deadline, "the helper's agent never registered: {:?}", sb.logged("start"));
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // a scan that runs after the record is there: the one that sees w1's
    // turn end; the listing waits for that scan to finish
    let mark = h.mark();
    assert!(h.cmd(&format!("say {w1} next t1 hi")).starts_with("ok say"));
    h.wait_state_from(mark, w1, "AwaitingInput", 20);
    let listed = h.cmd("helpers");
    assert!(listed.contains(&format!("{a}:Host:Starting")), "{listed}");
    std::fs::remove_file(&late).unwrap();
    h.wait_line(20, |l| l.contains(&working(a)));
    let waiting = format!("HelperState {{ h: HelperId({a}), state: AwaitingInput");
    assert!(!h.seen.iter().any(|l| l.contains(&waiting)), "{}", h.seen.join("\n"));
}
