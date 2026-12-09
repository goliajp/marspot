//! The host's inbox on disk, helper runs kept by tag, and a `say` to a
//! helper.  Stand-in agents only.

mod support;

use std::process::Command;
use std::time::{Duration, Instant};

use support::{Host, Sandbox, kill9_gone};

/// `marspot-peer send --from tester <to> <text>`, retried until the
/// name is there.
fn send_outside(sb: &Sandbox, to: &str, text: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let out = Command::new(support::peer_bin())
            .args(["send", "--from", "tester", to, text])
            .env("HOME", sb.dir.join("home"))
            .env_remove("CLAUDE_CONFIG_DIR")
            .output()
            .unwrap();
        if out.status.success() {
            return;
        }
        assert!(Instant::now() < deadline, "{}", String::from_utf8_lossy(&out.stderr));
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// The host's inbox once `f` accepts it, within `secs`.
fn inbox_until(h: &mut Host, cmd: &str, secs: u64, f: impl Fn(&str) -> bool) -> String {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let rows = h.cmd(cmd);
        if f(&rows) {
            return rows;
        }
        assert!(Instant::now() < deadline, "{rows}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn log_has(sb: &Sandbox, text: &str, secs: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        if std::fs::read_to_string(sb.log()).unwrap_or_default().contains(text) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// Messages to the host keep their numbers through a host killed and
/// opened again; what was acknowledged is not read again, and the next
/// message takes the next number.
#[test]
fn embed_the_host_s_inbox_survives_a_kill_and_resumes_after_the_ack() {
    let sb = Sandbox::new();
    let mut h = sb.host();
    for n in 1..=3 {
        send_outside(&sb, support::HOST, &format!("note-{n}"));
    }
    let rows = inbox_until(&mut h, "inbox - 10", 10, |r| r.contains("note-3"));
    assert!(rows.starts_with("ok inbox 1|-|") && rows.contains(";2|-|") && rows.contains(";3|-|"), "{rows}");
    assert!(h.cmd("ack 2").starts_with("ok ack"));
    h.kill9();

    let mut h = sb.host();
    let rows = h.cmd("inbox - 10");
    assert!(rows.starts_with("ok inbox 3|-|") && rows.ends_with("note-3"), "only the unacknowledged one: {rows}");
    send_outside(&sb, support::HOST, "note-4");
    h.wait_line(10, |l| l.contains("event Inbox { id: InboxId(4), to: None }"));
    let after = h.cmd("inbox 3 10");
    assert!(after.starts_with("ok inbox 4|") && after.ends_with("|note-4") && !after.contains("note-3"), "{after}");
}

/// A full inbox refuses a message back to its sender, who is told why,
/// and keeps what it holds; once read and acknowledged it takes more.
#[test]
fn embed_a_full_inbox_refuses_back_to_the_sender() {
    let mut sb = Sandbox::new();
    sb.extra_env.push(("EMBED_HOST_INBOX".into(), "2,1000000".into()));
    let mut h = sb.host();
    let w1 = h.start(&sb, "w1");
    h.wait_state(w1, "AwaitingInput", 20);
    let sock = sb.state().join("inbox.sock");
    let raw = |w: &str| format!("FAKE-RAW {} {w}", sock.display());
    let said = h.cmd(&format!("say {w1} next t1 {} {} {}", raw("m-one"), raw("m-two"), raw("m-three")));
    assert!(said.starts_with("ok say"), "{said}");
    assert!(log_has(&sb, "queue-full", 20), "the sender was told: {:?}", sb.logged("control"));
    let told = sb.logged("control").join("\n");
    assert!(told.contains("is full (2 messages"), "{told}");
    let rows = inbox_until(&mut h, "inbox - 10", 10, |r| r.contains("m-two"));
    assert!(rows.contains("m-one") && !rows.contains("m-three"), "{rows}");

    assert!(h.cmd("ack 2").starts_with("ok ack"));
    h.wait_state(w1, "AwaitingInput, tag: Some(\"t1\")", 20);
    assert!(h.cmd(&format!("say {w1} next t2 {}", raw("m-four"))).starts_with("ok say"));
    inbox_until(&mut h, "inbox - 10", 20, |r| r.contains("m-four"));
}

/// A helper that ended is found by its tag after the host came back,
/// with why it ended and where its result is.
#[test]
fn embed_an_ended_helper_is_found_by_its_tag_after_a_restart() {
    let sb = Sandbox::new();
    let mut h = sb.host();
    let a = h.cmd(&format!("helper host {} job-7 count the files", sb.work().display()));
    let id: u64 = a.strip_prefix("ok helper ").unwrap_or_else(|| panic!("{a}")).trim().parse().unwrap();
    h.wait_line(30, |l| l.contains(&format!("HelperEnded {{ h: HelperId({id}), why: Done")));
    h.kill9();

    let mut h = sb.host();
    let runs = h.cmd("runs job-7");
    let result = sb.state().join(format!("helpers/{id}/result.md"));
    assert_eq!(runs, format!("ok runs {id}:Host:Ended:job-7:Some(Done):{}", result.display()));
    assert_eq!(h.cmd("runs job-8").trim_end(), "ok runs");
    assert_eq!(h.cmd("helpers").trim_end(), "ok helpers", "not among the running");
}

/// A `say` to a helper waits for the turn in progress, then is its next
/// turn; addressed as a session it is not found.
#[test]
fn embed_a_say_to_a_helper_lands_between_turns() {
    say_between_turns(Sandbox::new());
}

/// The same, with an agent that takes its next message a second after
/// its turn ends: the result is written and the agent waits for input
/// in that second, and the helper must not be ended with the message
/// still in its inbox.  Without the messages pending kept, it ends the
/// helper in that second on every run.
#[test]
fn embed_a_helper_is_not_ended_before_it_takes_a_say() {
    let mut sb = Sandbox::new();
    sb.extra_env.push(("FAKE_EMBED_TAKE_S".into(), "1".into()));
    say_between_turns(sb);
}

/// Two says handed over in one turn are both taken, each its own turn,
/// with an agent slow to take each next message; then the helper is
/// done.
#[test]
fn embed_two_says_in_one_turn_are_both_taken_before_the_helper_is_done() {
    let mut sb = Sandbox::new();
    sb.extra_env.push(("FAKE_EMBED_TAKE_S".into(), "1".into()));
    let mut h = sb.host();
    let id = held_helper(&sb, &mut h);
    for text in ["first-say", "second-say"] {
        let said = h.cmd(&format!("sayh {id} next - {text}"));
        assert!(said.starts_with("ok sayh"), "{said}");
    }
    std::fs::remove_file(sb.hold()).unwrap();
    let ended = h.wait_line(30, |l| l.contains(&format!("HelperEnded {{ h: HelperId({id})")));
    assert!(ended.contains("why: Done"), "{ended}");
    let turns = sb.logged("turn");
    assert!(turns.len() == 3 && turns[1].ends_with("\tfirst-say") && turns[2].ends_with("\tsecond-say"), "{turns:?}");
}

/// A say the agent takes into the turn under way, as claude 2.1.340
/// takes a message sent mid-turn (a meta user record, no turn of its
/// own), is taken: the helper is done when that turn ends.
#[test]
fn embed_a_say_taken_into_the_turn_under_way_lets_the_helper_end() {
    taken_into_the_turn("meta");
}

/// The same, written as earlier versions write it: a `queued_command`
/// attachment with the origin inside it.
#[test]
fn embed_a_say_queued_as_an_attachment_lets_the_helper_end() {
    taken_into_the_turn("attachment");
}

fn taken_into_the_turn(shape: &str) {
    let mut sb = Sandbox::new();
    sb.extra_env.push(("FAKE_EMBED_QUEUED".into(), shape.into()));
    let mut h = sb.host();
    let id = held_helper(&sb, &mut h);
    let said = h.cmd(&format!("sayh {id} now - mid-turn"));
    assert!(said.starts_with("ok sayh"), "{said}");
    assert!(log_has(&sb, "queued\t", 20), "{:?}", sb.logged("queued"));
    std::fs::remove_file(sb.hold()).unwrap();
    let ended = h.wait_line(20, |l| l.contains(&format!("HelperEnded {{ h: HelperId({id})")));
    assert!(ended.contains("why: Done"), "{ended}");
    assert_eq!(sb.logged("turn").len(), 1, "no turn of its own: {:?}", sb.logged("turn"));
}

/// A say handed over after the helper's end as done was queued, while
/// the slow thread that ends helpers is busy elsewhere, declines that
/// end: the helper takes the say as its next turn and only then is
/// done.  The slow thread is held in the 4 s it waits between two
/// restores of a resident session whose process was killed twice; the
/// agent takes its next message 6 s after a turn, so the say is still
/// pending when the end is reached.
#[test]
fn embed_a_say_after_a_queued_done_declines_that_end() {
    let mut sb = Sandbox::new();
    sb.extra_env.push(("FAKE_EMBED_TAKE_S".into(), "6".into()));
    let mut h = sb.host();
    let w1 = h.start(&sb, "w1");
    let id = held_helper(&sb, &mut h);
    kill9_gone(sb.l3_pid(w1));
    h.wait_line(20, |l| l.contains(&format!("SessionRestored {{ s: SessionId({w1}), how: Resumed }}")));
    kill9_gone(sb.l3_pid(w1));
    // the second restore is taken up and waits its spacing
    std::thread::sleep(Duration::from_millis(300));
    std::fs::remove_file(sb.hold()).unwrap();
    h.wait_line(10, |l| l.contains(&format!("HelperState {{ h: HelperId({id}), state: AwaitingInput")));
    let said = h.cmd(&format!("sayh {id} next - after-the-end"));
    assert!(said.starts_with("ok sayh"), "{said}");
    let ended = h.wait_line(40, |l| l.contains(&format!("HelperEnded {{ h: HelperId({id})")));
    assert!(ended.contains("why: Done"), "{ended}");
    let facts = std::fs::read_to_string(sb.state().join("events.log")).unwrap();
    assert!(facts.contains(&format!("helper-end-declined\t{id}\tDone")), "{facts}");
    let turns = sb.logged("turn");
    assert!(turns.iter().any(|t| t.ends_with("\tafter-the-end")), "the say was its next turn: {turns:?}");
}

/// A say its agent never takes, handed over after the helper's end as
/// done was queued, declines that end and still ends the helper once
/// the host's `unread_s` passed.  The declined end leaves the helper's
/// `unread_s` deadline unwatched until the watch thread looks again, and
/// only the decline's wake makes it look, so nothing else may wake the
/// watch thread then.
/// The slow thread is held in the 4 s spacing before the restore of
/// w2, a session ended meanwhile, so that restore does nothing: w1,
/// restored just before, settles in that spacing, the deaf agent writes
/// nothing and no session is busy.  Without the wake the next one is
/// the usage timer, a minute or more away.
#[test]
fn embed_a_say_never_taken_after_a_queued_done_ends_the_helper_unread() {
    let mut sb = Sandbox::new();
    sb.extra_env.push(("FAKE_EMBED_DEAF".into(), "1".into()));
    sb.extra_env.push(("EMBED_HOST_UNREAD_S".into(), "3".into()));
    let mut h = sb.host();
    let m = h.mark();
    let w1 = h.start(&sb, "w1");
    let w2 = h.start(&sb, "w2");
    for w in [w1, w2] {
        h.wait_from(m, 20, |l| l.contains(&format!("SessionState {{ s: SessionId({w}), state: AwaitingInput")));
    }
    let id = held_helper(&sb, &mut h);
    // the first restore is not spaced, the ones after it are
    kill9_gone(sb.l3_pid(w1));
    h.wait_line(20, |l| l.contains(&format!("SessionRestored {{ s: SessionId({w1}), how: Resumed }}")));
    kill9_gone(sb.l3_pid(w1));
    kill9_gone(sb.l3_pid(w2));
    std::thread::sleep(Duration::from_millis(300));
    let m = h.mark();
    std::fs::remove_file(sb.hold()).unwrap();
    h.wait_from(m, 10, |l| l.contains(&format!("HelperState {{ h: HelperId({id}), state: AwaitingInput")));
    let said = h.cmd(&format!("sayh {id} next - never-taken"));
    assert!(said.starts_with("ok sayh"), "{said}");
    h.wait_from(m, 20, |l| l.contains(&format!("SessionRestored {{ s: SessionId({w1}), how: Resumed }}")));
    // the slow thread has taken up w2's restore and waits its spacing
    std::thread::sleep(Duration::from_millis(300));
    let ended_w2 = h.cmd(&format!("end {w2}"));
    assert!(ended_w2.starts_with("ok end"), "{ended_w2}");
    let declined = format!("helper-end-declined\t{id}\tDone");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !std::fs::read_to_string(sb.state().join("events.log")).unwrap().contains(&declined) {
        assert!(Instant::now() < deadline, "no {declined:?} in the facts");
        std::thread::sleep(Duration::from_millis(20));
    }
    let at = Instant::now();
    let ended = h.wait_line(10, |l| l.contains(&format!("HelperEnded {{ h: HelperId({id})")));
    assert!(ended.contains("why: Unread"), "{ended}");
    assert!(at.elapsed() < Duration::from_secs(5), "ended {:?} after the end was declined", at.elapsed());
}

/// A helper whose agent never takes a say handed to it, waiting for
/// input with its result written, is ended once the host's `unread_s`
/// passed, the message's id named in its end; not before.
#[test]
fn embed_a_helper_whose_agent_never_takes_a_say_ends_naming_it() {
    let mut sb = Sandbox::new();
    sb.extra_env.push(("FAKE_EMBED_DEAF".into(), "1".into()));
    sb.extra_env.push(("EMBED_HOST_UNREAD_S".into(), "3".into()));
    let mut h = sb.host();
    let id = held_helper(&sb, &mut h);
    let said = h.cmd(&format!("sayh {id} next - never-taken"));
    assert!(said.starts_with("ok sayh"), "{said}");
    std::fs::remove_file(sb.hold()).unwrap();
    assert!(log_has(&sb, "deaf\t", 20), "{:?}", sb.logged("deaf"));
    let dropped = Instant::now();
    let msg_id = sb.logged("deaf")[0].rsplit('\t').next().unwrap().to_string();
    assert_eq!(msg_id.len(), 36, "a uuid: {msg_id}");
    let ended = h.wait_line(30, |l| l.contains(&format!("HelperEnded {{ h: HelperId({id})")));
    assert!(dropped.elapsed() >= Duration::from_secs(2), "ended {:?} after the message was dropped", dropped.elapsed());
    assert!(ended.contains(&format!("why: Unread {{ ids: [\"{msg_id}\"] }}")), "{ended}");
    assert!(ended.contains("result: Some(\"result of: a long task\")"), "{ended}");
    let runs = h.cmd("runs tb");
    assert!(runs.contains(&format!("Some(Unread {{ ids: [\"{msg_id}\"] }})")), "{runs}");
}

/// A helper started on "a long task" whose first turn is under way and
/// held there.
fn held_helper(sb: &Sandbox, h: &mut Host) -> u64 {
    std::fs::write(sb.hold(), "").unwrap();
    let a = h.cmd(&format!("helper host {} tb a long task", sb.work().display()));
    let id: u64 = a.strip_prefix("ok helper ").unwrap_or_else(|| panic!("{a}")).trim().parse().unwrap();
    h.wait_line(20, |l| l.contains(&format!("HelperState {{ h: HelperId({id}), state: Working")));
    // its first turn has begun, so its inbox is up (the start line
    // names the task too)
    let deadline = Instant::now() + Duration::from_secs(10);
    while !sb.logged("turn").iter().any(|l| l.contains("Read the task in")) {
        assert!(Instant::now() < deadline, "{:?}", sb.logged("start"));
        std::thread::sleep(Duration::from_millis(50));
    }
    id
}

fn say_between_turns(sb: Sandbox) {
    let mut h = sb.host();
    let id = held_helper(&sb, &mut h);
    let wrong = h.cmd(&format!("say {id} next - not a session"));
    assert!(wrong.starts_with("err say") && wrong.contains(&format!("no session {id}")), "{wrong}");
    let said = h.cmd(&format!("sayh {id} next t2 between-turns"));
    assert!(said.starts_with("ok sayh"), "{said}");
    assert!(!log_has(&sb, "between-turns", 2), "not into the turn in progress");
    std::fs::remove_file(sb.hold()).unwrap();
    assert!(log_has(&sb, "between-turns", 20), "{:?}", sb.logged("turn"));
    let turns = sb.logged("turn");
    assert!(turns[0].contains("Read the task in") && turns[1].ends_with("\tbetween-turns"), "{turns:?}");
    let ended = h.wait_line(20, |l| l.contains(&format!("HelperEnded {{ h: HelperId({id})")));
    assert!(ended.contains("why: Done"), "{ended}");
}
