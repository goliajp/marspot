//! The record on disk: lines a reader skips, replay with and without
//! the snapshot, and how much a month of traffic leaves behind.

use std::fs;
use std::path::PathBuf;

use super::book::Book;
use super::event::{Ev, Event, How, Kind, Ms, day_of};
use super::machine::{HOUR, Mail};
use super::step::{Input, Submit};
use super::store::{RETENTION, Retention};

pub(super) const T0: Ms = 1_700_000_000_000;
const DAY: Ms = 24 * HOUR;

pub(super) struct Dir(pub PathBuf);

impl Dir {
    pub(super) fn new() -> Dir {
        let d = std::env::temp_dir().join(format!("mail-log-{}", crate::rand::hex(8)));
        fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn all_kinds() -> Vec<Event> {
    let accepted = |relay, shell_relay| Ev::Accepted { kind: Kind::Question, from: "a#1".into(), to: "b#2".into(), in_reply_to: Some("p".into()), expect_reply: false, len: 9, relay, shell_relay };
    [
        accepted(false, false),
        accepted(true, false),
        accepted(false, true),
        Ev::Held { until: T0 + 1 },
        Ev::Attempt,
        Ev::Handed { session: "s".into() },
        Ev::AttemptFailed { reason: "r".into() },
        Ev::Rehand { reason: "r".into() },
        Ev::Started { turn: "t".into(), opened: Some(true) },
        Ev::Started { turn: "t".into(), opened: Some(false) },
        Ev::Started { turn: "t".into(), opened: None },
        Ev::TurnEnded { turn: "t".into() },
        Ev::Answered { answer: "x".into(), how: How::Relay, tell: false },
        Ev::HandedBack,
        Ev::Read,
        Ev::Lapsed,
        Ev::Failed { reason: "r".into() },
        Ev::Notified { to: "uds:/s.sock".into(), reason: None },
        Ev::Notified { to: "uds:/s.sock".into(), reason: Some("gone".into()) },
    ]
    .into_iter()
    .map(|ev| Event::new(T0, "m-1", ev))
    .collect()
}

#[test]
fn every_event_reads_back_as_written() {
    for e in all_kinds() {
        assert_eq!(Event::parse(&e.to_line()), Some(e.clone()), "{}", e.to_line());
    }
}

#[test]
fn a_reader_skips_unknown_events_and_fields_and_other_versions() {
    let line = r#"{"v":1,"at":5,"id":"m","ev":"handed","session":"s","later_field":{"x":[1]}}"#;
    assert_eq!(Event::parse(line), Some(Event::new(5, "m", Ev::Handed { session: "s".into() })));
    assert_eq!(Event::parse(r#"{"v":1,"at":5,"id":"m","ev":"teleported"}"#), None);
    assert_eq!(Event::parse(r#"{"v":2,"at":5,"id":"m","ev":"read"}"#), None);
    assert_eq!(Event::parse(r#"{"v":0,"at":5,"id":"m","ev":"read"}"#), None);
    assert_eq!(Event::parse(r#"{"v":1,"at":5,"id":"m","ev":"read""#), None);
}

/// Lines from before a field was written: a start that cannot say
/// whether it opened its turn, and an accepted message that is no relay.
#[test]
fn older_lines_read_their_missing_fields_as_unknown_and_no_relay() {
    let started = Event::parse(r#"{"v":1,"at":5,"id":"m","ev":"started","turn":"t"}"#).unwrap();
    assert_eq!(started.ev, Ev::Started { turn: "t".into(), opened: None });
    let accepted = Event::parse(r#"{"v":1,"at":5,"id":"m","ev":"accepted","kind":"answer","from":"a#1","to":"b#2","expect_reply":false,"len":1}"#).unwrap();
    assert!(matches!(accepted.ev, Ev::Accepted { relay: false, shell_relay: false, .. }));
}

/// An idle notice's outcome is a fact of its own, on no open message:
/// this build's replay keeps no state for it, and a build from before
/// it skips the line as an event it does not know.
#[test]
fn a_notified_line_opens_nothing_and_an_older_reader_skips_it() {
    let line = Event::new(5, "sub-1", Ev::Notified { to: "uds:/s.sock".into(), reason: Some("gone".into()) }).to_line();
    let mut m = super::machine::Mail::default();
    m.apply(&Event::parse(&line).unwrap());
    assert!(m.open.is_empty() && m.ended.is_empty());
    // the reader before it knew the same versions and these events only
    let known = ["accepted", "attempt", "handed", "attempt_failed", "rehand", "started", "turn_ended", "answered", "handed_back", "read", "lapsed", "failed"];
    let ev = crate::json::parse(&line).unwrap().str_at("ev").unwrap().to_string();
    assert!(!known.contains(&ev.as_str()), "an older reader drops it as it drops any event it does not know");
}

#[test]
fn days_are_utc() {
    assert_eq!(day_of(T0), "20231114");
    assert_eq!(day_of(0), "19700101");
    assert_eq!(day_of(951_782_400_000), "20000229");
}

pub(super) fn submit(id: &str, from: &str, to: &str, body: &str) -> Input {
    Input::Submit(Submit { id: id.into(), from: from.into(), to: to.into(), body: body.into(), in_reply_to: None, expect_reply: true, name: None, refuse: None })
}

pub(super) fn take(b: &mut Book, input: Input, now: Ms, n: &mut u32) {
    let mut new_id = || {
        *n += 1;
        format!("gen-{n}")
    };
    b.take(input, now, &mut new_id).unwrap();
}

/// Some open and some closed messages, on two days.
fn traffic(b: &mut Book) {
    let mut n = 0;
    for (i, at) in [T0, T0 + 1000, T0 + DAY].into_iter().enumerate() {
        let q = format!("q{i}");
        take(b, submit(&q, "a#1", "b#2", "hello"), at, &mut n);
        take(b, Input::HandOk { id: q.clone(), session: "s".into() }, at + 1, &mut n);
        if i == 0 {
            take(b, Input::TurnStarted { pane: "b#2".into(), turn: "t".into(), ids: vec![q.clone()], opened: vec![] }, at + 2, &mut n);
            take(b, Input::TurnEnded { pane: "b#2".into(), turn: "t".into(), text: Some("hi".into()), who: None }, at + 3, &mut n);
        }
    }
}

pub(super) fn reopen(dir: &Dir) -> Mail {
    Book::open(&dir.0, RETENTION).unwrap().mail
}

#[test]
fn the_snapshot_and_a_whole_replay_give_the_same_state() {
    let d = Dir::new();
    let mut b = Book::open(&d.0, RETENTION).unwrap();
    traffic(&mut b);
    let mut n = 100;
    take(&mut b, Input::TurnStarted { pane: "b#2".into(), turn: "t2".into(), ids: vec!["q1".into()], opened: vec![] }, T0 + DAY + 5, &mut n);
    b.log.snapshot(&b.mail).unwrap();
    take(&mut b, submit("after", "a#1", "b#2", "x"), T0 + DAY + 10, &mut n);
    let live = b.mail.open.clone();
    drop(b);
    assert_eq!(reopen(&d).open, live, "snapshot plus the record after it");
    fs::remove_file(d.0.join("open.snapshot")).unwrap();
    assert_eq!(reopen(&d).open, live, "the record alone");
    fs::write(d.0.join("open.snapshot"), r#"{"v":9,"day":"x","pos":0,"open":[]}"#).unwrap();
    assert_eq!(reopen(&d).open, live, "a snapshot of another version is ignored");
    assert!(live.contains_key("after") && live.contains_key("gen-1"));
    assert_eq!(live["q1"].started_at, Some(T0 + DAY + 5), "a started message keeps when it started, so its limit");
    assert_eq!(live["q0"].phase, super::machine::Phase::Answered, "answered, the answer not yet handed back");
}

#[test]
fn a_line_cut_short_by_a_crash_is_dropped_and_the_next_one_starts_clean() {
    let d = Dir::new();
    let mut b = Book::open(&d.0, RETENTION).unwrap();
    traffic(&mut b);
    let before = b.mail.open.clone();
    drop(b);
    let last = d.0.join(format!("{}.log", day_of(T0 + DAY)));
    let mut text = fs::read(&last).unwrap();
    text.extend_from_slice(br#"{"v":1,"at":1,"id":"q2","ev":"fail"#);
    fs::write(&last, &text).unwrap();
    let _ = fs::remove_file(d.0.join("open.snapshot"));
    let mut b = Book::open(&d.0, RETENTION).unwrap();
    assert_eq!(b.mail.open, before, "as if the cut line was never written");
    let mut n = 200;
    take(&mut b, Input::PaneClosed { pane: "b#2".into() }, T0 + DAY + 50, &mut n);
    let after = b.mail.open.clone();
    drop(b);
    let _ = fs::remove_file(d.0.join("open.snapshot"));
    assert_eq!(reopen(&d).open, after, "the line after the cut reads");
    assert!(fs::read_to_string(&last).unwrap().lines().all(|l| Event::parse(l).is_some()));
}

fn dir_bytes(p: &std::path::Path) -> u64 {
    fs::read_dir(p).unwrap().flatten().map(|e| if e.file_type().unwrap().is_dir() { dir_bytes(&e.path()) } else { e.metadata().unwrap().len() }).sum()
}

/// A message asked, answered and the answer read, at `at`.
fn exchange(b: &mut Book, q: &str, body: &str, at: Ms, n: &mut u32) {
    take(b, submit(q, "a#1", "b#2", body), at, n);
    take(b, Input::HandOk { id: q.into(), session: "s".into() }, at + 1, n);
    take(b, Input::TurnStarted { pane: "b#2".into(), turn: q.into(), ids: vec![q.into()], opened: vec![] }, at + 2, n);
    take(b, Input::TurnEnded { pane: "b#2".into(), turn: q.into(), text: Some(body.into()), who: None }, at + 3, n);
    let a = format!("gen-{n}");
    take(b, Input::HandOk { id: a.clone(), session: "s".into() }, at + 4, n);
    take(b, Input::TurnStarted { pane: "a#1".into(), turn: a.clone(), ids: vec![a], opened: vec![] }, at + 5, n);
}

/// A month of traffic, every message answered and read, under caps that
/// hold a few days of it: the record never passes its caps by more than
/// one step's writing, and keeps no more days than it should.  Large
/// texts for half the month, so the bodies' cap is the one that removes
/// days, then small ones, so the record's cap is.  Few messages a day
/// with caps to match: every message is synced to the drive, and what is
/// tested is the sizes, not the count.
#[test]
fn a_month_of_traffic_stays_under_the_caps() {
    let d = Dir::new();
    let caps = Retention { days: 15, log_cap: 10 << 10, body_cap: 256 << 10 };
    let mut b = Book::open(&d.0, caps).unwrap();
    let (large, per_day, gap) = ("x".repeat(32 << 10), 2, 6 * HOUR);
    let (mut n, mut peak, mut kept) = (0, (0, 0), Vec::new());
    for (days, body) in [(0..15, large.as_str()), (15..30, "x")] {
        for day in days {
            for i in 0..per_day {
                exchange(&mut b, &format!("d{day}-{i}"), body, T0 + day * DAY + i * gap, &mut n);
            }
            assert!(b.mail.open.is_empty(), "day {day}: everything was read");
            peak = (peak.0.max(b.log.sizes.log_total()), peak.1.max(b.log.sizes.body_total()));
            let on_disk = dir_bytes(&d.0);
            assert!(on_disk <= caps.log_cap + caps.body_cap + (64 << 10), "day {day}: {on_disk} bytes on disk");
        }
        kept.push((super::log::days_in(&d.0).unwrap(), b.log.sizes.log_total(), b.log.sizes.body_total()));
    }
    let (large_days, large_log, _) = &kept[0];
    assert!(large_days.len() <= 3 && *large_log < caps.log_cap, "the bodies' cap removed days: {kept:?}");
    let (small_days, _, small_bodies) = &kept[1];
    assert!(small_days.len() > 3 && small_days.len() < 15 && *small_bodies < caps.body_cap / 8, "the record's cap removed days: {kept:?}");
    assert!(peak.0 <= caps.log_cap + (1 << 10), "record peak {}", peak.0);
    assert!(peak.1 <= caps.body_cap, "bodies peak {}", peak.1);
    assert_eq!(small_days.last().map(String::as_str), Some(day_of(T0 + 29 * DAY + (per_day - 1) * gap + 5).as_str()));
}

#[test]
fn days_past_the_limit_go_but_never_a_day_with_an_open_message() {
    let d = Dir::new();
    let mut b = Book::open(&d.0, RETENTION).unwrap();
    let mut n = 0;
    take(&mut b, submit("open", "a#1", "b#2", "kept"), T0, &mut n);
    take(&mut b, Input::HandOk { id: "open".into(), session: "s".into() }, T0, &mut n);
    for day in 1..20 {
        let q = format!("c{day}");
        take(&mut b, submit(&q, "external:x", "b#2", "gone"), T0 + day * DAY, &mut n);
        take(&mut b, Input::HandOk { id: q.clone(), session: "s".into() }, T0 + day * DAY, &mut n);
        take(&mut b, Input::TurnStarted { pane: "b#2".into(), turn: q.clone(), ids: vec![q], opened: vec![] }, T0 + day * DAY, &mut n);
    }
    assert_eq!(super::log::days_in(&d.0).unwrap().len(), 20, "the open message holds its day and every day after");
    take(&mut b, Input::PaneClosed { pane: "b#2".into() }, T0 + 19 * DAY + 1, &mut n);
    assert!(b.mail.open.values().all(|m| m.kind == Kind::Notice), "only the notice to the asker is open");
    b.settle(T0 + 19 * DAY + 2).unwrap();
    let days = super::log::days_in(&d.0).unwrap();
    assert_eq!(days.first().map(String::as_str), Some(day_of(T0 + 5 * DAY).as_str()), "{days:?}");
    assert!(!d.0.join("bodies").join(day_of(T0)).exists());
}

#[test]
fn a_full_store_refuses_new_messages() {
    let d = Dir::new();
    let caps = Retention { days: 15, log_cap: 1 << 20, body_cap: 10_000 };
    let mut b = Book::open(&d.0, caps).unwrap();
    let mut n = 0;
    let body = "y".repeat(4000);
    take(&mut b, submit("q1", "a#1", "b#2", &body), T0, &mut n);
    take(&mut b, submit("q2", "a#1", "b#2", &body), T0, &mut n);
    let mut new_id = || "never".to_string();
    let out = b.take(submit("q3", "a#1", "b#2", &body), T0, &mut new_id).unwrap();
    assert!(matches!(out.answer, Some(Err(ref e)) if e.contains("full")), "{out:?}");
    assert_eq!(b.mail.open.len(), 2);
    assert!(b.log.full);
    assert_eq!(b.log.pinned_by(&b.mail).as_deref(), Some("q1"), "the status names the message that holds the oldest day");
    let mut new_id = || "never".to_string();
    b.take(submit("q4", "a#1", "b#2", &body), T0 + 1, &mut new_id).unwrap();
    assert_eq!(b.log.full_changes, 1, "one warning while it stays full");
    take(&mut b, Input::PaneClosed { pane: "b#2".into() }, T0 + 2, &mut n);
    take(&mut b, Input::Tick, T0 + 16 * DAY, &mut n);
    b.settle(T0 + 16 * DAY).unwrap();
    assert!(b.mail.open.is_empty(), "{:?}", b.mail.open);
    assert!(!b.log.full, "no longer full once the day can go");
    assert_eq!(b.log.full_changes, 2, "and a word when that changes");
}
