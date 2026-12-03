use super::*;
use crate::lease::tests::temp_dir;

fn sample() -> Readings {
    Readings {
        agent: Agent::Claude,
        read_at: 1_795_000_000,
        accounts: vec![AccountUsage {
            profile: 3,
            label: "P3".into(),
            open: true,
            read_at: 1_795_000_100,
            windows: vec![
                WindowReading { name: "week".into(), used: 0.42, resets_at: Some(1_795_400_000) },
                WindowReading { name: "model:fable-5-2".into(), used: 0.3, resets_at: None },
            ],
            refused_at: None,
            missed_at: None,
        }],
    }
}

#[test]
fn readings_read_back_as_written() {
    let mut r = sample();
    assert!(!r.to_json().contains("refused_at") && !r.to_json().contains("missed_at"), "only where there is one");
    assert_eq!(parse(&r.to_json()).unwrap(), Some(r.clone()));
    r.accounts[0].refused_at = Some(1_795_000_200);
    r.accounts[0].missed_at = Some(1_795_000_220);
    assert_eq!(parse(&r.to_json()).unwrap(), Some(r));
}

#[test]
fn a_bad_entry_is_left_out_on_its_own() {
    let text = r#"{"v":1,"agent":"claude","read_at":100,"extra":1,"accounts":[
        {"profile":1,"label":"P1","windows":[{"name":"week","used":0.5},{"name":"week5","used":"x"},{"name":"big","used":11}]},
        {"profile":999,"label":"P9","windows":[]},
        {"label":"none","windows":[]},
        {"profile":2,"label":"P2","read_at":"soon","windows":[]},
        {"profile":4,"label":"P4","windows":[],"open":false},
        7]}"#;
    let r = parse(text).unwrap().unwrap();
    assert_eq!(r.accounts.len(), 2);
    assert_eq!((r.accounts[0].profile, r.accounts[0].read_at, r.accounts[0].windows.len()), (1, 100, 1));
    assert!(!r.accounts[1].open);
}

#[test]
fn a_file_that_does_not_read_is_none_and_a_newer_one_is_refused() {
    for t in ["", "{", "[]", "{\"v\":1}", "{\"v\":1,\"agent\":\"nobody\",\"read_at\":1}", "{\"v\":1.5,\"agent\":\"claude\",\"read_at\":1}", "\u{0}"] {
        assert_eq!(parse(t).unwrap(), None, "{t}");
    }
    assert!(matches!(parse("{\"v\":2,\"agent\":\"claude\",\"read_at\":1}"), Err(Error::Version { theirs: 2, .. })));
    let deep = format!("{}{}", "[".repeat(5000), "]".repeat(5000));
    assert_eq!(parse(&deep).unwrap(), None);
}

#[test]
fn a_reading_goes_stale_after_fifteen_minutes() {
    let a = &sample().accounts[0];
    assert!(!a.stale(a.read_at + STALE_S));
    assert!(a.stale(a.read_at + STALE_S + 1));
}

#[test]
fn the_file_is_replaced_whole_and_another_agents_is_not_read() {
    let d = temp_dir("usage");
    assert_eq!(read(&d, Agent::Claude).unwrap(), None);
    write(&d, &sample()).unwrap();
    assert_eq!(read(&d, Agent::Claude).unwrap(), Some(sample()));
    std::fs::write(d.usage(Agent::Codex), sample().to_json()).unwrap();
    assert_eq!(read(&d, Agent::Codex).unwrap(), None);
    std::fs::write(d.usage(Agent::Kimi), vec![0xff, 0xfe, 0x00]).unwrap();
    assert_eq!(read(&d, Agent::Kimi).unwrap(), None);
    let _ = std::fs::remove_dir_all(d.root());
}
