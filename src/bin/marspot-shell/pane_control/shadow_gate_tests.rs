//! The shadow gate's view of changes made after an observation.

use super::*;

#[test]
fn shadow_gate_waits_are_bounded() {
    let gate = Gate::default();
    let held = gate.enter(GATE_WITHIN).unwrap();
    let t = Instant::now();
    let r = std::thread::scope(|s| s.spawn(|| gate.enter(Duration::from_millis(50)).map(|_| ())).join().unwrap());
    assert_eq!(r.unwrap_err().code, ErrorCode::LimitRate);
    assert!(t.elapsed() < Duration::from_secs(2));
    drop(held);
    gate.enter(Duration::ZERO).unwrap();
}

fn view(at: Instant, sessions: &[(u64, u64)]) -> Observation {
    let entries = sessions
        .iter()
        .map(|&(id, shadow_of)| {
            let e = marspot_term::session_registry::SessionEntry {
                id,
                pid: 0,
                socket: "/nonexistent".into(),
                cols: 80,
                rows: 24,
                title: String::new(),
                cwd: "/w".into(),
                proto_version: 0,
                created_at_unix: 0,
                shm_name: String::new(),
                shell_child_pid: 0,
                build: String::new(),
                stamps_regions: false,
                shadow_of,
            };
            (e, true)
        })
        .collect();
    Observation::from_parts(at, marspot_proc::ProcTable::from_rows(Vec::new()), entries, |_| None)
}

#[test]
fn shadow_gate_change_older_than_the_view_is_ignored() {
    let gate = Gate::default();
    let held = gate.enter(GATE_WITHIN).unwrap();
    let before = Instant::now();
    held.record(2, 1);
    std::thread::sleep(Duration::from_millis(5));
    // the newer view shows pane 2 back in a window: it wins
    let newer = held.tree(&view(Instant::now(), &[(1, 0), (2, 0)]));
    assert_eq!(newer.parent_of(2), 0);
    let older = held.tree(&view(before, &[(1, 0), (2, 0)]));
    assert_eq!(older.parent_of(2), 1);
}

#[test]
fn shadow_gate_change_on_the_same_tick_as_the_view_counts() {
    let gate = Gate::default();
    let held = gate.enter(GATE_WITHIN).unwrap();
    held.record(2, 1);
    let at = gate.lock().changes.back().unwrap().at;
    assert_eq!(held.tree(&view(at, &[(1, 0), (2, 0)])).parent_of(2), 1);
}

#[test]
fn shadow_gate_full_of_live_changes_refuses_and_keeps_the_oldest() {
    let gate = Gate::default();
    for sid in 0..KEEP_CAP as u64 {
        gate.enter(GATE_WITHIN).unwrap().record(100 + sid, 1);
    }
    let r = gate.enter(GATE_WITHIN).map(|_| ()).unwrap_err();
    assert_eq!(r.code, ErrorCode::LimitRate);
    assert!(r.retry_after_ms.is_some_and(|ms| ms > 25_000 && ms <= 30_000), "{r:?}");
    // the refusal left the gate free, and nothing was dropped
    assert!(!gate.lock().busy);
    assert_eq!(gate.lock().changes.front().map(|c| c.sid), Some(100));
    // once the oldest has expired there is room again
    gate.lock().changes.front_mut().unwrap().at = Instant::now().checked_sub(KEEP_FOR + Duration::from_secs(1)).unwrap();
    let held = gate.enter(Duration::ZERO).unwrap();
    assert_eq!(held.tree(&view(Instant::now().checked_sub(KEEP_FOR).unwrap(), &[])).parent_of(100), 0);
    assert_eq!(held.tree(&view(Instant::now().checked_sub(KEEP_FOR).unwrap(), &[])).parent_of(101), 1);
}

#[test]
fn shadow_gate_unanswered_open_counts_until_expired() {
    let gate = Gate::default();
    let held = gate.enter(GATE_WITHIN).unwrap();
    let obs = view(Instant::now(), &[(1, 0)]);
    std::thread::sleep(Duration::from_millis(5));
    held.record_unanswered(1);
    held.record_unanswered(1);
    let tree = held.tree(&obs);
    assert_eq!(tree.live(), 3);
    let shadows = tree.shadows();
    assert_eq!(shadows.len(), 2);
    assert!(shadows.iter().all(|s| *s >= UNANSWERED_SIDS && tree.parent_of(*s) == 1), "{shadows:?}");
}

#[test]
fn shadow_gate_closed_pane_stops_counting_at_once() {
    let gate = Gate::default();
    let mut sessions = vec![(1, 0)];
    sessions.extend((2..10).map(|sid| (sid, 1)));
    let obs = view(Instant::now(), &sessions);
    std::thread::sleep(Duration::from_millis(5));
    // closed after the view was taken, which still has it live
    gate.closed(5);
    let held = gate.enter(GATE_WITHIN).unwrap();
    let tree = held.tree(&obs);
    assert_eq!(tree.shadows().len(), 7);
    assert!(!tree.shadows().contains(&5));
    assert_eq!(tree.live(), 8);
    // a later view that still lists the closed session does not count it either
    let newer = held.tree(&view(Instant::now(), &sessions));
    assert_eq!(newer.shadows().len(), 7);
}

#[test]
fn shadow_gate_closes_never_fill_the_gate() {
    let gate = Gate::default();
    for sid in 0..2 * KEEP_CAP as u64 {
        gate.closed(100 + sid);
    }
    assert_eq!(gate.lock().closed.len(), KEEP_CAP);
    assert_eq!(gate.lock().closed.front().map(|c| c.1), Some(100 + KEEP_CAP as u64));
    gate.enter(Duration::ZERO).unwrap();
}
