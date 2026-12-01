use super::*;
use crate::lease::tests::temp_dir;

fn line(at: i64, kind: &str) -> Line {
    Line { at, kind: kind.into(), holder: "app".into(), profile: Some(2), model: None, session: 5, detail: String::new() }
}

#[test]
fn days_are_utc_dates() {
    assert_eq!(day(0), "1970-01-01");
    assert_eq!(day(951_782_400), "2000-02-29");
    assert_eq!(day(1_791_072_000 + 86_399), "2026-10-04");
}

#[test]
fn plans_stop_at_one_mib_and_facts_at_four() {
    let d = temp_dir("facts-cap");
    let at = 1_795_000_000;
    let path = d.facts().join(format!("claude-{}.log", day(at)));
    std::fs::write(&path, vec![b'x'; PLAN_CAP as usize]).unwrap();
    assert!(!append(&d, Agent::Claude, Weight::Plan, &line(at, "no_account")).unwrap());
    assert!(append(&d, Agent::Claude, Weight::Fact, &line(at, "placed")).unwrap());
    std::fs::write(&path, vec![b'x'; FACT_CAP as usize]).unwrap();
    assert!(!append(&d, Agent::Claude, Weight::Fact, &line(at, "placed")).unwrap());
    // the next day starts empty
    assert!(append(&d, Agent::Claude, Weight::Plan, &line(at + 86_400, "no_account")).unwrap());
    let _ = std::fs::remove_dir_all(d.root());
}

#[test]
fn a_new_day_removes_the_days_past_keeping() {
    let d = temp_dir("facts-keep");
    let at = 1_795_000_000;
    let old = d.facts().join(format!("codex-{}.log", day(at - (KEEP_DAYS + 1) * 86_400)));
    let kept = d.facts().join(format!("codex-{}.log", day(at - (KEEP_DAYS - 1) * 86_400)));
    let other = d.facts().join("notes.txt");
    for p in [&old, &kept, &other] {
        std::fs::write(p, "{}\n").unwrap();
    }
    assert!(append(&d, Agent::Codex, Weight::Fact, &line(at, "placed")).unwrap());
    assert!(!old.exists() && kept.exists() && other.exists());
    let text = std::fs::read_to_string(d.facts().join(format!("codex-{}.log", day(at)))).unwrap();
    assert_eq!(text, "{\"at\":1795000000,\"kind\":\"placed\",\"holder\":\"app\",\"session\":5,\"profile\":2}\n");
    let _ = std::fs::remove_dir_all(d.root());
}
