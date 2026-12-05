use std::collections::HashMap;
use std::fs;
use std::time::SystemTime;

use super::*;

const U1: &str = "0d9e3c1a-6b2f-4c8e-9a1d-2f3b4c5d6e7f";
const U2: &str = "5a6b7c8d-9e0f-4a1b-8c2d-3e4f5a6b7c8d";

fn meta(config: &std::path::Path, cwd: &str, uuid: &str) -> BindMeta {
    BindMeta {
        bound_by: "test",
        profile_num: 1,
        config_dir: Some(config.to_string_lossy().into_owned()),
        uuid: uuid.into(),
        claude: crate::plugins::pidtree::ProcId { pid: 1, start_us: 0 },
        project_basename: String::new(),
        project_dir: Some(cwd.into()),
        refused_at: None,
        transcript_at: SystemTime::UNIX_EPOCH,
        has_transcript: true,
    }
}

#[test]
fn allocation_a_pane_whose_session_left_the_newest_files_keeps_its_transcript() {
    let root = std::env::temp_dir().join(format!("marspot-alloc-transcript-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let project = root.join("projects").join("-w-a-b--cache-x");
    fs::create_dir_all(&project).unwrap();
    let file = project.join(format!("{U1}.jsonl"));
    fs::write(&file, "{}\n").unwrap();
    let m = meta(&root, "/w/a-b/.cache/x", U1);
    let none = HashMap::new();
    assert_eq!(transcript_of(&m, &none), Some(file.clone()), "found by its own name when no scan lists it");
    let elsewhere = root.join("elsewhere.jsonl");
    let info = SessionInfo { session_id: U1.into(), project_dir: String::new(), jsonl_path: elsewhere.clone(), last_mtime: SystemTime::UNIX_EPOCH, last_size: 0, has_conversation: true };
    let seen = HashMap::from([(elsewhere.clone(), info)]);
    assert_eq!(transcript_of(&m, &seen), Some(elsewhere), "what the scan lists comes first");
    assert_eq!(transcript_of(&meta(&root, "/w/a-b/.cache/x", U2), &none), None, "no file, no transcript");
    fs::remove_dir_all(&root).unwrap();
}

/// A session id is another process's word: one not shaped as a UUID is
/// never joined into a path, and a project path is named as the CLI
/// names it, a character outside the BMP as two dashes.
#[test]
fn allocation_a_session_id_not_shaped_as_a_uuid_finds_no_transcript() {
    let root = std::env::temp_dir().join(format!("marspot-alloc-uuid-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let project = root.join("projects").join("-w-x");
    fs::create_dir_all(&project).unwrap();
    for id in ["../x", "u-1", "x"] {
        fs::write(project.join(format!("{id}.jsonl")), "{}\n").unwrap_or_default();
        assert_eq!(transcript_of(&meta(&root, "/w/x", id), &HashMap::new()), None, "{id}");
    }
    let wide = root.join("projects").join("-w------x");
    fs::create_dir_all(&wide).unwrap();
    fs::write(wide.join(format!("{U1}.jsonl")), "{}\n").unwrap();
    assert_eq!(transcript_of(&meta(&root, "/w/\u{1F600}\u{e9}\u{3042}/x", U1), &HashMap::new()), Some(wide.join(format!("{U1}.jsonl"))));
    fs::remove_dir_all(&root).unwrap();
}

/// A logout a pane met closes the account's five-hour window to the
/// planner as the feed's `auth_error` does, until the feed reads the
/// account again after it.
#[test]
fn allocation_a_logout_a_pane_met_leaves_the_five_hours_unplanned() {
    use marspot_agent::quota::room::{Refusal, Window};
    let dir = std::env::temp_dir().join(format!("marspot-alloc-logouts-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let mut file = LogoutsFile::new(dir.clone());
    assert!(file.read().is_empty(), "no file, no logouts");
    let mut seen = super::super::seen::Seen::default();
    seen.note(1, &Refusal { at: 1000, model: String::new(), logged_out: true, window: Window::Week });
    fs::write(dir.join(super::super::seen::FILE), seen.changed().unwrap()).unwrap();
    let logged_out = file.read().clone();
    assert_eq!(logged_out.get(&1), Some(&1000));
    let account = |profile, measured_at| AccountIn { profile, week_used: 0.5, fable_used: None, fable_known: true, week_renews: 9000, fable_renews: 9000, open: true, measured_at, supply: Vec::new(), five: Some((0.5, Some(5000))) };
    // read before the logout: closed; read after it: logged in again
    let mut a = [account(1, 900), account(2, 900), account(1, 1100)];
    seen_logged_out(&mut a, &logged_out);
    assert_eq!(a.map(|x| x.five.is_some()), [false, true, true]);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn allocation_a_renewal_the_feed_omits_is_a_week_from_the_scan() {
    let now = 1_795_000_000;
    let read = |renews_at, at| {
        let week = Window { span: Span::Week, scope: Scope::All, used: Some(0.3), renews_at, observed_at: now - 60, inside: None };
        account_in(&Account { agent: "claude", profile: 1, billing_group: None, windows: vec![week], grants: None, wallet: None, refusing: Some(false) }, at).unwrap()
    };
    for at in [now, now + 2] {
        let x = read(None, at);
        assert_eq!((x.week_renews, x.fable_renews), (at + 604_800, at + 604_800));
        assert_eq!(x, read(Some(at + 604_800), at), "as if the feed had named it");
        let q = x.reading(at, 0.0);
        assert_eq!((q.t, q.tf), (168.0, 168.0));
    }
}

/// The accounts the plan reads follow the profile directories while it
/// runs: nine, a tenth, the fifth removed, then up to twelve; one login
/// at two numbers counts once.
#[test]
fn allocation_accounts_follow_the_profiles_from_nine_to_twelve() {
    use crate::plugins::claudecode::{discover_profiles_in, email_in};
    let tmp = marspot_term::test_env::TempDir::new("alloc-nine-to-twelve");
    let mut env = marspot_term::test_env::EnvGuard::new();
    env.set("HOME", tmp.path()).set("MARSPOT_STATE_DIR", tmp.join("state"));
    let now = 1_794_300_000;
    let at = crate::plugins::usage::iso_utc(now);
    let row = |n: u8| {
        format!(r#"{{"name":"P{n}","email":"p{n}@example","status":"allowed","utilization_5h":null,"utilization_7d":{},"reset_5h":null,"reset_7d":{},"collected_at":"{at}","model_limits":[]}}"#, f64::from(n) / 100.0, now + 86_400)
    };
    let rows: Vec<String> = (1..=12).map(row).collect();
    let usage = marspot::cc_usage::parse(&format!(r#"{{"generated_at":"{at}","accounts":[{}]}}"#, rows.join(","))).unwrap();
    let log_in = |n: u8, mail: &str| {
        let dir = tmp.join(format!(".claude-profile-{n}"));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(".claude.json"), format!("{{\n  \"oauthAccount\": {{\n    \"emailAddress\": \"{mail}\"\n  }}\n}}")).unwrap();
    };
    let profiles_now = || -> Vec<(u8, Option<String>)> {
        discover_profiles_in(tmp.path()).into_iter().map(|n| (n, email_in(&tmp.join(format!(".claude-profile-{n}/.claude.json"))))).collect()
    };
    let plan = || {
        let accounts = accounts_of(&profiles_now(), &[], &usage, now);
        let left: f64 = accounts.iter().map(|a| 1.0 - a.week_used).sum();
        (accounts.iter().map(|a| a.profile).collect::<Vec<u8>>(), (left * 100.0).round() as i64)
    };
    let room = |ns: &[u8]| ns.iter().map(|n| 100 - i64::from(*n)).sum::<i64>();
    for n in 1..=9 {
        log_in(n, &format!("p{n}@example"));
    }
    assert_eq!(plan(), ((1..=9).collect(), room(&[1, 2, 3, 4, 5, 6, 7, 8, 9])));
    log_in(10, "p10@example");
    assert_eq!(plan(), ((1..=10).collect(), room(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10])), "9 before 10");
    fs::remove_dir_all(tmp.join(".claude-profile-5")).unwrap();
    let without_five = [1, 2, 3, 4, 6, 7, 8, 9, 10];
    assert_eq!(plan(), (without_five.to_vec(), room(&without_five)));
    log_in(11, "p11@example");
    log_in(12, "p12@example");
    let twelve = [1, 2, 3, 4, 6, 7, 8, 9, 10, 11, 12];
    assert_eq!(plan(), (twelve.to_vec(), room(&twelve)));
    // P12 logged in again to P3's account: one account, planned under
    // P3, its room counted once
    log_in(12, "p3@example");
    let eleven = [1, 2, 3, 4, 6, 7, 8, 9, 10, 11];
    assert_eq!(plan(), (eleven.to_vec(), room(&eleven)));
    assert_eq!(first_of(&profiles_now(), 12), 3, "P12's panes count on P3");
}
