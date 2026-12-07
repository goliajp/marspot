use std::fs::{File, OpenOptions, create_dir_all, write};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use marspot_term::test_env::TempDir;

use super::RolloutIndex;

const CWD: &str = "/workspace/project";
const FIRST: &str = "01a24500-0000-7000-8000-00000000000d";
const SECOND: &str = "01a24500-0000-7000-8000-00000000000e";
const MISSING: &str = "01a24500-0000-7000-8000-00000000000f";

fn rollout(home: &Path, thread: &str, effort: &str, at: SystemTime) -> PathBuf {
    let day = home.join("sessions/2026/12/05");
    create_dir_all(&day).unwrap();
    let path = day.join(format!("rollout-2026-12-05T15-59-21-{thread}.jsonl"));
    let head = format!(r#"{{"type":"session_meta","payload":{{"cwd":"{CWD}"}}}}"#);
    let turn = format!(r#"{{"type":"turn_context","payload":{{"model":"gpt-6.2-sol","effort":"{effort}","cwd":"{CWD}"}}}}"#);
    write(&path, format!("{head}\n{turn}\n")).unwrap();
    File::options().write(true).open(&path).unwrap().set_modified(at).unwrap();
    path
}

fn effort(index: &mut RolloutIndex, home: &Path, thread: Option<&str>) -> Option<String> {
    index.facts_for_pane(home, Some(CWD), thread).and_then(|facts| facts.effort)
}

#[test]
fn two_threads_in_one_directory_have_independent_badge_efforts() {
    let home = TempDir::new("codex-badge-threads");
    let now = SystemTime::now();
    let first = rollout(home.path(), FIRST, "medium", now - Duration::from_secs(5));
    rollout(home.path(), SECOND, "low", now);
    let mut index = RolloutIndex::default();

    // The directory heuristic used by the old badge selects the other rollout.
    assert_eq!(effort(&mut index, home.path(), None).as_deref(), Some("low"));
    assert_eq!(effort(&mut index, home.path(), Some(FIRST)).as_deref(), Some("medium"));
    assert_eq!(effort(&mut index, home.path(), Some(SECOND)).as_deref(), Some("low"));
    assert_eq!(effort(&mut index, home.path(), Some(MISSING)), None);

    let mut file = OpenOptions::new().append(true).open(first).unwrap();
    writeln!(file, r#"{{"type":"event_msg","payload":{{"type":"thread_settings_applied","thread_id":"{FIRST}","thread_settings":{{"model":"gpt-6.2-sol","reasoning_effort":"high","cwd":"{CWD}"}}}}}}"#).unwrap();
    file.set_modified(now + Duration::from_secs(1)).unwrap();

    assert_eq!(effort(&mut index, home.path(), Some(FIRST)).as_deref(), Some("high"));
    assert_eq!(effort(&mut index, home.path(), Some(SECOND)).as_deref(), Some("low"));
}

#[test]
fn switching_homes_resolves_even_the_same_thread_id_under_the_new_home() {
    let old = TempDir::new("codex-badge-old-account");
    let new = TempDir::new("codex-badge-new-account");
    let now = SystemTime::now();
    rollout(old.path(), FIRST, "medium", now);
    rollout(new.path(), FIRST, "high", now);
    let mut index = RolloutIndex::default();

    for thread in [None, Some(FIRST)] {
        assert_eq!(effort(&mut index, old.path(), thread).as_deref(), Some("medium"));
        assert_eq!(effort(&mut index, new.path(), thread).as_deref(), Some("high"));
    }
}
