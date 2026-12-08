//! A turn that ended before its thread was followed is known once it
//! is, with whose it was: without it a codex started by hand whose only
//! turn is its first one would hold its pane for good.

use marspot_agent::switch::rules::Col;
use marspot_peer::json::{self, Value};

use super::super::moving_tests::{Rig, SID, T, bind, rig};
use super::super::refusal::TurnEnds;
use super::super::views::threads;
use super::super::worker::Event;
use crate::plugins::switch_guard::Guard;
use crate::plugins::switch_guard::tests::Host;

/// `turn` that ended as `status`.
fn ended(turn: String, status: &str) -> String {
    turn.replace(r#""status":"completed""#, &format!(r#""status":"{status}""#))
}

/// A finished turn as `thread/turns/list` gives it: codex gives what is
/// typed into its TUI a `clientId` of its own.
fn turn(id: &str, client: &str, text: &str, at: i64, error: &str) -> String {
    format!(
        r#"{{"id":"{id}","items":[{{"type":"userMessage","id":"u","clientId":"{client}","content":[{{"type":"text","text":"{text}"}}]}},{{"type":"agentMessage","id":"m","text":"done"}}],"itemsView":"summary","status":"completed","error":{error},"startedAt":{at},"completedAt":{at}}}"#
    )
}

/// The thread's turns, oldest first.
fn ran(r: &Rig, turns: &[String]) {
    let v = json::parse(&format!("[{}]", turns.join(","))).unwrap();
    let mut s = r.daemon.state.lock().unwrap();
    s.read_turns.retain(|(t, _)| t != T);
    s.read_turns.push((T.into(), v));
}

fn serve(r: &mut Rig, events: Vec<Event>) -> TurnEnds {
    r.w.stash.extend(events);
    r.w.stash.push_back(Event::Stop);
    r.w.serve();
    threads()[&SID].ends.clone()
}

fn went_idle(r: &Rig) -> Event {
    let msg: Value = json::parse(&format!(r#"{{"method":"thread/status/changed","params":{{"threadId":"{T}","status":{{"type":"idle"}}}}}}"#)).unwrap();
    Event::Rpc { home: r.home.clone(), msg }
}

/// Bind the pane again, its thread not yet one that can be subscribed to.
fn unsubscribed(r: &mut Rig) {
    let b = r.w.bindings.remove(&SID).expect("bound by the rig");
    r.w.unbind(SID, b);
    r.daemon.state.lock().unwrap().refused.push("thread/resume");
    let (home, cwd, codex) = (r.home.clone(), r.cwd.clone(), r.codex);
    bind(&mut r.w, &home, &cwd, codex);
    assert!(!r.w.bindings[&SID].subscribed);
    r.daemon.state.lock().unwrap().refused.clear();
}

#[test]
fn the_first_turn_of_a_session_is_known_to_have_ended() {
    let mut r = rig();
    unsubscribed(&mut r);
    ran(&r, &[turn("t1", "d7c4511a", "say hello", 1_000, "null")]);
    let idle = went_idle(&r);
    let ends = serve(&mut r, vec![idle]);
    assert!(r.w.bindings[&SID].subscribed);
    assert_eq!(ends, TurnEnds { refused: None, done_at: Some(1_000), own_done_at: Some(1_000) });
    // read once, not after every event
    let asked = r.daemon.asked("thread/turns/list");
    serve(&mut r, vec![Event::MoveEnded, Event::MoveEnded]);
    assert_eq!(r.daemon.asked("thread/turns/list"), asked);
}

#[test]
fn a_first_turn_refused_for_usage_is_known_as_a_refusal() {
    let mut r = rig();
    unsubscribed(&mut r);
    ran(&r, &[turn("t1", "d7c4511a", "say hello", 1_000, r#"{"message":"limit","codexErrorInfo":"usageLimitExceeded"}"#)]);
    let idle = went_idle(&r);
    let ends = serve(&mut r, vec![idle]);
    assert_eq!(ends, TurnEnds { refused: Some((1_000, Some("t1".into()))), done_at: None, own_done_at: None });
}

/// Nor is a turn marspot's message started the person's, whether this
/// shell handed it (by its id) or the one before it did (by its text).
#[test]
fn a_turn_on_a_message_of_marspots_is_not_the_persons() {
    let mut r = rig();
    let (home, w) = (r.home.clone(), &mut r.w);
    w.hand_over(&home, T, "go on".into(), None, "m-go-on".into()).0.unwrap();
    let mail = r#"<cross-session-message from=\"uds:/x.sock\">\nhi\n</cross-session-message>"#;
    ran(&r, &[turn("t1", "typed", "x", 900, "null"), turn("t2", "m-go-on", "go on", 1_000, "null"), turn("t3", "m-before", mail, 1_100, "null")]);
    let ends = serve(&mut r, vec![Event::MoveEnded]);
    assert_eq!((ends.done_at, ends.own_done_at), (Some(1_100), Some(900)));
}

/// The same for the notices marspot puts in without an envelope, whose
/// ids a restarted shell no longer has.
#[test]
fn a_turn_on_a_notice_of_marspots_is_not_the_persons() {
    use super::super::codex_mail::codex_fallback::{delivered_text, undelivered_text};
    let idle = marspot_peer::notice::idle_text("gds", "idle", None).unwrap();
    for text in [idle, delivered_text("gds", "0123456789", false), undelivered_text("gds", "0123456789", "gone")] {
        let mut r = rig();
        let said = text.replace('"', "\\\"");
        ran(&r, &[turn("t1", "m-before", &said, 1_000, "null")]);
        let ends = serve(&mut r, vec![Event::MoveEnded]);
        assert_eq!((ends.done_at, ends.own_done_at), (Some(1_000), None), "{text}");
    }
}

/// A turn no message started (codex going on with a goal) is nobody's.
#[test]
fn a_listed_turn_without_a_user_message_is_not_the_persons() {
    let mut r = rig();
    let bare = r#"{"id":"t1","items":[{"type":"agentMessage","id":"m","text":"done"}],"itemsView":"summary","status":"completed","error":null,"startedAt":1000,"completedAt":1000}"#;
    ran(&r, &[bare.into()]);
    let ends = serve(&mut r, vec![Event::MoveEnded]);
    assert_eq!((ends.done_at, ends.own_done_at), (Some(1_000), None));
}

/// One event of a turn on the rig's thread.
fn heard(r: &Rig, method: &str, rest: &str) -> Event {
    Event::Rpc { home: r.home.clone(), msg: json::parse(&format!(r#"{{"method":"{method}","params":{{"threadId":"{T}",{rest}}}}}"#)).unwrap() }
}

/// A turn heard live, on the user messages `prompts` (their client ids).
fn live(r: &Rig, id: &str, prompts: &[&str]) -> Vec<Event> {
    live_as(r, id, prompts, "completed")
}

/// One that ended as `status`.
fn live_as(r: &Rig, id: &str, prompts: &[&str], status: &str) -> Vec<Event> {
    let mut ev = vec![heard(r, "turn/started", &format!(r#""turn":{{"id":"{id}"}}"#))];
    ev.extend(prompts.iter().map(|c| heard(r, "item/completed", &format!(r#""turnId":"{id}","item":{{"type":"userMessage","id":"u","clientId":"{c}","content":[]}}"#))));
    ev.push(heard(r, "turn/completed", &format!(r#""turn":{{"id":"{id}","status":"{status}","error":null}}"#)));
    ev
}

/// The codex plugin's tick over the rig's pane: the column it is in
/// then, and how often the end of a turn has lifted a hold.
fn tick(r: &Rig, g: &mut Guard, host: &Host, source: Option<&str>) -> (Col, usize) {
    g.saw(host, SID, r.codex, Some(2), source.map(str::to_string), threads()[&SID].ends.own_done_at);
    let lifted = host.said("svc.switch.person").iter().filter(|l| l.contains("col=P1 on=0 why=turn_done")).count();
    (g.person(SID, false, None).col(), lifted)
}

/// A codex typed at the shell is held until the turn typed into it
/// ended, and that is the session's first, which nobody hears.
#[test]
fn a_codex_a_person_started_is_let_go_after_their_turn() {
    let mut r = rig();
    unsubscribed(&mut r);
    let started = (r.codex.start_us / 1_000_000) as i64;
    let (host, mut g) = (Host::default(), Guard::new("codex"));
    serve(&mut r, vec![]);
    tick(&r, &mut g, &host, Some("shell"));
    assert_eq!(tick(&r, &mut g, &host, None), (Col::P1, 0), "no turn yet");
    ran(&r, &[turn("t1", "d7c4511a", "say hello", started + 5, "null")]);
    let idle = went_idle(&r);
    serve(&mut r, vec![idle]);
    assert_eq!(tick(&r, &mut g, &host, None), (Col::P0, 1), "the first turn");
    for n in 2..5 {
        let more = live(&r, &format!("t{n}"), &["d7c4511b"]);
        serve(&mut r, more);
        assert_eq!(tick(&r, &mut g, &host, None), (Col::P0, 1), "turn {n}: let go once, and for good");
    }
}

/// A prompt stopped with Esc, or one that failed on something else than
/// usage such as an expired login, leaves the hold, heard or read.
#[test]
fn a_turn_that_was_stopped_or_failed_leaves_the_hold() {
    for status in ["interrupted", "failed"] {
        for heard_live in [true, false] {
            let mut r = rig();
            let (host, mut g) = (Host::default(), Guard::new("codex"));
            r.codex.start_us -= 60_000_000;
            let started = (r.codex.start_us / 1_000_000) as i64;
            let events = if heard_live {
                live_as(&r, "t1", &["d7c4511a"], status)
            } else {
                ran(&r, &[ended(turn("t1", "d7c4511a", "say hello", started + 5, "null"), status)]);
                vec![Event::MoveEnded]
            };
            let ends = serve(&mut r, events);
            assert!(ends.done_at.is_some_and(|t| t > started), "{status}, live={heard_live}: {ends:?}");
            tick(&r, &mut g, &host, Some("shell"));
            assert_eq!(tick(&r, &mut g, &host, None), (Col::P1, 0), "{status}, live={heard_live}");
            let typed = live(&r, "t2", &["d7c4511b"]);
            serve(&mut r, typed);
            assert_eq!(tick(&r, &mut g, &host, None), (Col::P0, 1), "a turn that ran to its end");
        }
    }
}

/// Nor do the turns of a session resumed by hand that ended before that
/// lift the hold, or one on a message of marspot's alone; one steered
/// into the person's turn does not keep it.
#[test]
fn a_session_a_person_resumed_is_let_go_after_their_turn_only() {
    for prompts in [&["d7c4511b"][..], &["d7c4511b", "m-1"], &["m-1", "d7c4511b"]] {
        let mut r = rig();
        let (host, mut g) = (Host::default(), Guard::new("codex"));
        // started a while back, so the turns heard now end after it
        r.codex.start_us -= 60_000_000;
        let started = (r.codex.start_us / 1_000_000) as i64;
        ran(&r, &[turn("t1", "d7c4511a", "say hello", started - 500, "null")]);
        let home = r.home.clone();
        r.w.hand_over(&home, T, "mail".into(), None, "m-1".into()).0.unwrap();
        assert_eq!(serve(&mut r, vec![Event::MoveEnded]).own_done_at, Some(started - 500));
        tick(&r, &mut g, &host, Some("shell"));
        assert_eq!(tick(&r, &mut g, &host, None), (Col::P1, 0), "a turn from before the start");
        let mail = live(&r, "t2", &["m-1"]);
        serve(&mut r, mail);
        assert_eq!(tick(&r, &mut g, &host, None), (Col::P1, 0), "a turn on a message alone");
        let typed = live(&r, "t3", prompts);
        serve(&mut r, typed);
        assert_eq!(tick(&r, &mut g, &host, None), (Col::P0, 1), "the person's turn on {prompts:?}");
    }
}

/// A codex a person resumed a while back, held, whose next turns are
/// heard live; and when it was started.
fn resumed(r: &mut Rig) -> (Host, Guard, i64) {
    let (host, mut g) = (Host::default(), Guard::new("codex"));
    r.codex.start_us -= 60_000_000;
    let started = (r.codex.start_us / 1_000_000) as i64;
    serve(r, vec![Event::MoveEnded]);
    tick(r, &mut g, &host, Some("shell"));
    assert_eq!(tick(r, &mut g, &host, None), (Col::P1, 0));
    (host, g, started)
}

/// What `thread/turns/list` gives of a turn still running: `done` as it
/// will have ended.
fn running(done: String, at: i64) -> String {
    ended(done, "inProgress").replace(&format!(r#""completedAt":{at}"#), r#""completedAt":null"#)
}

/// Codex going on with a goal of the resumed session is no turn of the
/// person's, heard live either; the next one they type is.
#[test]
fn a_goal_turn_heard_live_leaves_the_hold() {
    let mut r = rig();
    let (host, mut g, started) = resumed(&mut r);
    let goal = live(&r, "t1", &[]);
    let ends = serve(&mut r, goal);
    assert!(ends.done_at.is_some_and(|t| t > started) && ends.own_done_at.is_none(), "{ends:?}");
    assert_eq!(tick(&r, &mut g, &host, None), (Col::P1, 0), "a goal turn");
    let typed = live(&r, "t2", &["d7c4511b"]);
    serve(&mut r, typed);
    assert_eq!(tick(&r, &mut g, &host, None), (Col::P0, 1), "a typed turn");
}

/// A typed turn listened to only from its middle is the person's by what
/// the thread says it took up: read while it ran, or once it ended when
/// the running one was listed without its items.
#[test]
fn a_typed_turn_heard_from_its_middle_ends_the_hold() {
    for items_while_running in [true, false] {
        let mut r = rig();
        let (host, mut g, started) = resumed(&mut r);
        let done = turn("t1", "d7c4511a", "say hello", started + 5, "null");
        if items_while_running {
            ran(&r, &[running(done.clone(), started + 5)]);
        } else {
            r.daemon.state.lock().unwrap().turns.push((T.into(), "t1".into()));
        }
        r.w.bindings.get_mut(&SID).unwrap().turns.ends_read = false;
        assert_eq!(serve(&mut r, vec![Event::MoveEnded]), TurnEnds::default(), "it still runs");
        if !items_while_running {
            r.daemon.state.lock().unwrap().turns.clear();
            ran(&r, &[done]);
        }
        let end = heard(&r, "turn/completed", r#""turn":{"id":"t1","status":"completed","error":null}"#);
        serve(&mut r, vec![end]);
        assert_eq!(tick(&r, &mut g, &host, None), (Col::P0, 1), "items while running: {items_while_running}");
    }
}

/// Reading the thread while a typed turn runs does not forget what was
/// heard of it.
#[test]
fn a_typed_turn_stays_the_persons_when_the_thread_is_read_meanwhile() {
    let mut r = rig();
    let (host, mut g, started) = resumed(&mut r);
    let mut events = live(&r, "t2", &["d7c4511b"]);
    let end = events.pop().unwrap();
    ran(&r, &[turn("t1", "d7c4511a", "say hello", started - 500, "null")]);
    r.daemon.state.lock().unwrap().turns.push((T.into(), "t2".into()));
    serve(&mut r, events);
    r.w.bindings.get_mut(&SID).unwrap().turns.ends_read = false;
    serve(&mut r, vec![Event::MoveEnded]);
    serve(&mut r, vec![end]);
    assert_eq!(tick(&r, &mut g, &host, None), (Col::P0, 1));
}

/// One marspot started or resumed (`launches::Seen` names no source) is
/// not held before or after its turns, and ends the hold of the codex
/// it takes the place of.
#[test]
fn a_codex_marspot_started_or_resumed_is_not_held() {
    let mut r = rig();
    let (host, mut g) = (Host::default(), Guard::new("codex"));
    serve(&mut r, vec![]);
    let before = marspot_proc::ProcId { pid: r.codex.pid - 1, start_us: r.codex.start_us };
    g.saw(&host, SID, before, Some(2), Some("shell".into()), None);
    assert_eq!(g.person(SID, false, None).col(), Col::P1);
    assert_eq!(tick(&r, &mut g, &host, None), (Col::P0, 0));
    assert!(host.said("svc.switch.person").iter().any(|l| l.contains("col=P1 on=0 why=exited")));
    let typed = live(&r, "t1", &["d7c4511b"]);
    serve(&mut r, typed);
    assert_eq!(tick(&r, &mut g, &host, None), (Col::P0, 0));
}

#[path = "codex_unheard_retry_tests.rs"]
mod retry;
