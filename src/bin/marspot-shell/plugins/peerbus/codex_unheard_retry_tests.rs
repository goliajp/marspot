//! A failed read of the turns that ended unheard is made again a few
//! times, on the events that come anyway, then left until the thread is
//! followed anew.

use super::super::super::codex_mail::READ_TRIES;
use super::super::super::moving_tests::{Rig, SID};
use super::super::super::refusal::TurnEnds;
use super::super::super::views::threads;
use super::super::super::worker::Event;
use super::{ran, serve, turn, unsubscribed, went_idle};

/// One pass per event, each failed read let come due again at once:
/// whether each pass left a read to make again.
fn passes(r: &mut Rig, n: usize) -> Vec<bool> {
    (0..n)
        .map(|_| {
            let t = &mut r.w.bindings.get_mut(&SID).unwrap().turns;
            t.ends_again_at = t.ends_again_at.map(|_| 0);
            serve(r, vec![Event::MoveEnded]);
            r.w.bindings[&SID].turns.ends_again_at.is_some()
        })
        .collect()
}

fn refuse(r: &Rig, refused: bool) {
    let mut s = r.daemon.state.lock().unwrap();
    s.refused.retain(|m| *m != "thread/turns/list");
    if refused {
        s.refused.push("thread/turns/list");
    }
}

#[test]
fn unlisted_turns_are_listed_again_a_few_times_then_left_until_followed_anew() {
    let mut r = rig_unread();
    let before = r.daemon.asked("thread/turns/list");
    let tries = READ_TRIES as usize;
    assert_eq!(passes(&mut r, tries), [vec![true; tries - 1], vec![false]].concat(), "again after each failure but the last");
    assert_eq!(r.daemon.asked("thread/turns/list") - before, tries, "one read per pass");
    passes(&mut r, 2);
    assert_eq!(r.daemon.asked("thread/turns/list") - before, tries, "not read again once given up");

    refuse(&r, false);
    ran(&r, &[turn("t1", "d7c4511a", "say hello", 1_000, "null")]);
    let b = r.w.bindings.get_mut(&SID).unwrap();
    b.stop_hearing();
    b.subscribed = true;
    let ends = serve(&mut r, vec![Event::MoveEnded]);
    assert_eq!(r.daemon.asked("thread/turns/list") - before, tries + 1, "read again once followed anew");
    assert_eq!(ends, TurnEnds { refused: None, done_at: Some(1_000), own_done_at: Some(1_000) });
}

/// The rig's thread, its turns to be read again and their list refused.
fn rig_unread() -> Rig {
    let mut r = super::rig();
    refuse(&r, true);
    r.w.bindings.get_mut(&SID).unwrap().turns.ends_read = false;
    r
}

/// The first turn of a session, read on a later try, is known once and
/// not read again.
#[test]
fn unlisted_turns_listed_on_a_later_try_are_known_once() {
    let mut r = super::rig();
    unsubscribed(&mut r);
    refuse(&r, true);
    ran(&r, &[turn("t1", "d7c4511a", "say hello", 1_000, "null")]);
    let idle = went_idle(&r);
    let before = r.daemon.asked("thread/turns/list");
    assert_eq!(serve(&mut r, vec![idle]), TurnEnds::default(), "nothing known from a failed read");
    assert_eq!(passes(&mut r, 1), [true], "a second failure, read again after it");
    refuse(&r, false);
    assert_eq!(passes(&mut r, 1), [false], "read, and not again");
    assert_eq!(threads()[&SID].ends, TurnEnds { refused: None, done_at: Some(1_000), own_done_at: Some(1_000) });
    let t = &r.w.bindings[&SID].turns;
    assert_eq!((t.ends_fails, t.ends_read), (0, true));
    let asked = r.daemon.asked("thread/turns/list");
    assert_eq!(asked - before, 3, "two failures and one read");
    passes(&mut r, 3);
    assert_eq!(r.daemon.asked("thread/turns/list"), asked, "read once, not after every event");
}
