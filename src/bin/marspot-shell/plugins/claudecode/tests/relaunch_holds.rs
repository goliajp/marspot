//! After a restart the person starts claude again by hand in many
//! panes.  Each is left where it was started only until it finishes a
//! turn the person started; then it is scheduled as any other pane.  A
//! pick holds on past a turn.

use super::*;

fn now() -> i64 {
    SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

fn told(host: &FakeHost, sid: u64) -> usize {
    let tag = format!("sid={sid} ");
    host.logged.lock().unwrap().iter().filter(|(e, l)| e == "quota.moving.told" && l.contains(&tag)).count()
}

fn protected(host: &FakeHost) -> Vec<String> {
    host.logged.lock().unwrap().iter().filter(|(e, _)| e == "svc.switch.protected").map(|(_, l)| l.clone()).collect()
}

/// One scan of every pane in `sids`, at rest; `done`: the panes that
/// have finished a turn a person started, and when.
fn scan(sids: &[u64], done: &[(u64, i64)]) -> ScanResult {
    let mut s = scan_of(sids[0], CcActivity::AwaitingUser);
    for &sid in &sids[1..] {
        s.sessions_seen.push(sid);
        s.new_activity.insert(sid, CcActivity::AwaitingUser);
        s.new_vetoes.insert(sid, (false, false));
        s.new_models.insert(sid, "opus-5-5".into());
    }
    s.turns_done.extend(done.iter().copied());
    s
}

/// Eight panes relaunched by hand on an account whose week is spent,
/// with room on another.
#[test]
fn panes_relaunched_by_hand_are_held_until_each_finishes_a_turn() {
    let home = quota_home("relaunch");
    marspot::settings::set_for_test(marspot::settings::Settings { cc_rebalance: marspot::settings::Rebalance::Off, ..Default::default() });
    let host = FakeHost::new(home.join("state"));
    let sids: Vec<u64> = (4_381..=4_388).collect();
    for sid in &sids {
        fs::write(model_push_dir().join(format!("u-{sid}")), "opus-5-5\n/t/x.jsonl\nmedium\npids=1\nid=claude-opus-5-5\n").unwrap();
    }
    let mut plugin = stranded_plugin(pane_on_p1(&home, &format!("u-{}", sids[0])), sids[0]);
    for &sid in &sids[1..] {
        plugin.last_meta.insert(sid, pane_on_p1(&home, &format!("u-{sid}")));
    }
    let start = now() - 60;
    for &sid in &sids {
        let id = plugin.last_meta[&sid].claude;
        plugin.started_by_hand(&host, sid, id, start, 1, "shell");
    }
    // the last one was placed by a pick as well: a turn does not end that
    plugin.picked_by_hand(&host, sids[7], start, Some(1));

    sweep_after_notice(&mut plugin, &host, &mut scan(&sids, &[]));
    assert!(sids.iter().all(|&s| told(&host, s) == 0), "{:?}", host.logged.lock().unwrap());
    assert!(protected(&host).last().unwrap().starts_with("p1=7 p2=1"), "{:?}", protected(&host));

    // a turn that ended before the start was the conversation it resumed
    sweep_after_notice(&mut plugin, &host, &mut scan(&sids, &[(sids[0], start - 5)]));
    assert_eq!(told(&host, sids[0]), 0);

    // three finish a turn: those three are scheduled, the rest stay
    let done: Vec<(u64, i64)> = [sids[0], sids[1], sids[2], sids[7]].iter().map(|&s| (s, now())).collect();
    sweep_after_notice(&mut plugin, &host, &mut scan(&sids, &done));
    for &sid in &sids[..3] {
        assert_eq!(told(&host, sid), 1, "sid {sid}: {:?}", host.logged.lock().unwrap());
        let lifted = host.logged.lock().unwrap().iter().any(|(e, l)| e == "svc.switch.person" && l == &format!("sid={sid} col=P1 on=0 why=turn_done"));
        assert!(lifted, "sid {sid}");
    }
    for &sid in &sids[3..] {
        assert_eq!(told(&host, sid), 0, "sid {sid} has not finished a turn, or was picked");
    }
    assert!(protected(&host).last().unwrap().starts_with("p1=4 p2=1"), "{:?}", protected(&host));
}
