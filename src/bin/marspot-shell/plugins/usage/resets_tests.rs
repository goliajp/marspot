use super::super::resets_store::{rebuild, HEADER};
use super::*;
use marspot::agent_resets::Grant;

const NOW: i64 = 1_795_719_456;

fn codex(left: u32, at: i64) -> AccountResets {
    let grant = Grant { kind: "codex_full".into(), left: Some(1), total: Some(1), ends_at: Some(1_796_070_363), ..Grant::default() };
    let resets = Reading { grants: vec![grant; left as usize], ..Reading::none(at, "app_server") };
    AccountResets { agent: "codex".into(), profile: 1, name: "Codex 1".into(), resets }
}

fn kimi() -> Account {
    Account { name: "Kimi 2".into(), last_read: NOW, ..Account::default() }
}

#[test]
fn a_reading_is_a_fact_only_when_it_says_something_new() {
    let dir = marspot_term::test_env::TempDir::new("usage-resets-facts");
    let mut r = Resets::new(dir.join("usage"), NOW);
    r.pass(vec![codex(4, NOW)], &[kimi()], NOW);
    r.pass(vec![codex(4, NOW + 300)], &[kimi()], NOW + 300);
    r.pass(vec![codex(3, NOW + 600)], &[], NOW + 600);
    let day = std::fs::read_to_string(dir.join(format!("usage/resets/{}.tsv", crate::plugins::claudecode::allocation_events::ymd(NOW)))).unwrap();
    let rows: Vec<&str> = day.lines().collect();
    assert_eq!(rows[0], HEADER.trim_end());
    assert_eq!(rows.len(), 4, "codex 4, kimi none, codex 3: {day}");
    assert!(rows[1].starts_with(&format!("{NOW}\tcodex\t1\tCodex 1\tapp_server\tread\t{{")), "{}", rows[1]);
    assert!(rows[2].contains("\tkimi\t2\tKimi 2\tnone\tread\t"));

    let file = marspot::agent_resets::parse(&std::fs::read_to_string(dir.join("usage/resets.json")).unwrap());
    let got: Vec<_> = file.iter().map(|a| (a.agent.as_str(), a.profile, a.resets.left_total(), a.resets.observed_at)).collect();
    assert_eq!(got, [("codex", 1, 3, NOW + 600), ("kimi", 2, 0, NOW + 300)], "the last of each account");

    // the derived file, lost, is the last fact of each account again
    let mut rebuilt = rebuild(&dir.join("usage/resets"));
    rebuilt.sort_by_key(|a| a.agent.clone());
    assert_eq!(rebuilt.len(), file.len());
    for (a, b) in rebuilt.iter().zip(&file) {
        assert_eq!((&a.agent, a.profile, &a.name), (&b.agent, b.profile, &b.name));
        assert!(a.resets.same_as(&b.resets), "{a:?} / {b:?}");
    }
    std::fs::remove_file(dir.join("usage/resets.json")).unwrap();
    let again = Resets::new(dir.join("usage"), NOW);
    assert_eq!(again.store().last().len(), 2, "a restart without the file starts from the facts");
}

#[test]
fn a_restart_does_not_write_again_what_the_last_run_wrote() {
    let dir = marspot_term::test_env::TempDir::new("usage-resets-restart");
    Resets::new(dir.join("usage"), NOW).pass(vec![codex(4, NOW)], &[], NOW);
    Resets::new(dir.join("usage"), NOW).pass(vec![codex(4, NOW + 300)], &[], NOW + 300);
    let day = std::fs::read_to_string(dir.join(format!("usage/resets/{}.tsv", crate::plugins::claudecode::allocation_events::ymd(NOW)))).unwrap();
    assert_eq!(day.lines().count(), 2, "{day}");
}

fn day_rows(dir: &marspot_term::test_env::TempDir) -> usize {
    let files = std::fs::read_dir(dir.join("usage/resets")).unwrap();
    files.flatten().map(|f| std::fs::read_to_string(f.path()).unwrap().lines().skip(1).count()).sum()
}

#[test]
fn a_restart_after_the_grants_ended_does_not_write_the_same_reading_again() {
    let dir = marspot_term::test_env::TempDir::new("usage-resets-ended");
    Resets::new(dir.join("usage"), NOW).pass(vec![codex(4, NOW)], &[], NOW);
    // resets.json leaves out the ended grants; the facts still hold them
    let later = 1_796_070_363 + 60;
    Resets::new(dir.join("usage"), later).pass(vec![codex(4, later)], &[], later);
    assert_eq!(day_rows(&dir), 1);
}

#[test]
fn a_reading_that_cannot_be_recorded_does_not_reach_the_derived_file() {
    let dir = marspot_term::test_env::TempDir::new("usage-resets-unrecorded");
    std::fs::create_dir_all(dir.join("usage")).unwrap();
    // the day files' directory cannot be made
    std::fs::write(dir.join("usage/resets"), "").unwrap();
    Resets::new(dir.join("usage"), NOW).pass(vec![codex(4, NOW)], &[], NOW);
    assert!(!dir.join("usage/resets.json").exists());
}

#[test]
fn day_files_past_fifteen_days_go_at_start_and_on_a_later_day_with_nothing_new() {
    let dir = marspot_term::test_env::TempDir::new("usage-resets-prune");
    let days = dir.join("usage/resets");
    std::fs::create_dir_all(&days).unwrap();
    let ymd = crate::plugins::claudecode::allocation_events::ymd;
    let old = days.join(format!("{}.tsv", ymd(NOW - 15 * 86_400)));
    let kept = days.join(format!("{}.tsv", ymd(NOW - 14 * 86_400)));
    std::fs::write(&old, HEADER).unwrap();
    std::fs::write(&kept, HEADER).unwrap();
    let mut r = Resets::new(dir.join("usage"), NOW);
    assert!(!old.exists() && kept.exists(), "at start");
    r.pass(vec![codex(4, NOW)], &[], NOW);

    // a day later the same reading writes nothing, and the files still age out
    let next = NOW + 86_400;
    r.pass(vec![codex(4, next)], &[], next);
    assert!(!kept.exists(), "fifteen days old by then");
    assert_eq!(day_rows(&dir), 1);
}

/// Readings an earlier version took from another program's feed are no
/// readings: a restart does not start from them and the derived file
/// leaves them out.
#[test]
fn facts_taken_from_another_programs_feed_are_left_out() {
    let dir = marspot_term::test_env::TempDir::new("usage-resets-foreign");
    let days = dir.join("usage/resets");
    std::fs::create_dir_all(&days).unwrap();
    let block = |source: &str| format!(r#"{{"observed_at":{NOW},"source":"{source}","read_outcome":"read","grants":[{{"kind":"claude_full","left":1,"total":1}}]}}"#);
    let rows = [
        format!("{NOW}\tclaude\t3\tClaude 3\tweb_usage\tread\t{}\n", block("web_usage")),
        format!("{NOW}\tcodex\t2\tCodex 2\tdevops_feed\tread\t{}\n", block("devops_feed")),
    ];
    let day = days.join(format!("{}.tsv", crate::plugins::claudecode::allocation_events::ymd(NOW)));
    std::fs::write(&day, format!("{HEADER}{}", rows.concat())).unwrap();
    assert!(rebuild(&days).is_empty(), "{:?}", rebuild(&days));

    let mut r = Resets::new(dir.join("usage"), NOW);
    r.pass(vec![codex(4, NOW)], &[], NOW);
    let file = marspot::agent_resets::parse(&std::fs::read_to_string(dir.join("usage/resets.json")).unwrap());
    let got: Vec<_> = file.iter().map(|a| (a.agent.as_str(), a.profile)).collect();
    assert_eq!(got, [("codex", 1)]);
}
