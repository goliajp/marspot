//! A pane told of a move on an earlier pass holds room on its target
//! from the pass's first choice, ahead of panes lower in the order.

use super::*;
use super::leaving::{RENEWS, write_feed};

/// Two panes on P1, which refuses; P2 is spent too.  P6 has 5% of its
/// week left: one pane at the default speed lasts there 7.5 h, two 3.7.
/// Pane 78 was told of a move to P6 on an earlier pass; pane 77, lower
/// in the order, is refused now.
fn scene(tag: &str) -> (TestHome, FakeHost, ClaudecodePlugin, ScanResult) {
    let home = quota_home(tag);
    fs::create_dir_all(home.join(".claude-profile-6/sessions")).unwrap();
    fs::write(home.join(".claude-profile-6/.claude.json"), format!(r#"{{"oauthAccount": {{"emailAddress": "{tag}6@example"}}}}"#)).unwrap();
    store_login(&home, 6);
    let now = rooms::unix_now();
    let row = |n: u8, status: &str, u7: f64| {
        format!(
            r#"{{"name":"{tag}{n}","email":"{tag}{n}@example","status":"{status}","utilization_5h":null,
                "utilization_7d":{u7},"reset_5h":null,"reset_7d":{RENEWS},"tier":"default_claude_max_20x",
                "collected_at":"{}","model_limits":[]}}"#,
            crate::plugins::usage::iso_utc(now)
        )
    };
    write_feed(&home, &[row(1, "rejected", 1.0), row(2, "rejected", 1.0), row(6, "allowed", 0.95)]);
    let host = FakeHost::new(home.join("state"));
    let mut plugin = stranded_plugin(pane_on_p1(&home, "u-77"), 77);
    plugin.last_meta.insert(78, pane_on_p1(&home, "u-78"));
    plugin.stranded.insert(78, crate::plugins::claudecode::bind_meta::Stranding { told: Some((6, now)), ..Default::default() });
    let mut result = scan_of(77, CcActivity::AwaitingUser);
    result.sessions_seen.push(78);
    result.new_activity.insert(78, CcActivity::AwaitingUser);
    result.new_vetoes.insert(78, (false, false));
    result.new_models.insert(78, "opus-5-5".into());
    (home, host, plugin, result)
}

/// P6 carries one of the two: the pane told first keeps it, and the
/// pane chosen for first in the pass holds on P1.
#[test]
fn a_move_told_on_an_earlier_pass_keeps_its_room_from_a_lower_pane() {
    let (_home, host, mut plugin, mut result) = scene("trm");
    sweep(&mut plugin, &host, &mut result);
    let told = |p: &ClaudecodePlugin, sid: u64| p.stranded.get(&sid).and_then(|s| s.told).map(|t| t.0);
    assert_eq!(told(&plugin, 78), Some(6), "{:?}", host.logged.lock().unwrap());
    assert_eq!(told(&plugin, 77), None, "{:?}", host.logged.lock().unwrap());
    pass_notice(&mut plugin);
    sweep(&mut plugin, &host, &mut result);
    let sent: Vec<u64> = host.sent.lock().unwrap().iter().map(|(s, _)| *s).collect();
    assert!(!sent.contains(&77), "{sent:?} {:?}", host.logged.lock().unwrap());
}
