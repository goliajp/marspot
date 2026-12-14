//! What a kept pane the keeper opens again may do with an account's
//! paid credits: a person's pane goes where it went before the setting
//! existed; a helper's shadow pane goes by the setting, as the helper did.

use marspot_term::kept_panes::{Extra, Kept};
use marspot_term::test_env::{EnvGuard, TempDir};

use super::line::{NoStart, start_op};
use super::tests::young_shell;
use crate::plugins::handoff::Agent;
use crate::plugins::usage::for_helpers::credits::fixture;
use crate::plugins::usage::login_read::signed_in::fixture::log_in;

/// A sandbox with `profiles` codex accounts logged in (none: only the
/// default home), each with its week used up and credits that would pay;
/// the setting unset.
fn world(tag: &str, profiles: &[u8]) -> (TempDir, EnvGuard) {
    let dir = TempDir::new(tag);
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", dir.join("state")).set("HOME", dir.join("home"));
    std::fs::create_dir_all(dir.join("home/.codex")).unwrap();
    for n in profiles {
        let p = dir.join(format!("home/.codex-profile-{n}"));
        std::fs::create_dir_all(&p).unwrap();
        log_in(Agent::Codex, &p, &format!("p{n}"));
    }
    let names: Vec<String> = if profiles.is_empty() { vec!["Codex".into()] } else { profiles.iter().map(|n| format!("Codex {n}")).collect() };
    fixture::write(&names.iter().map(|n| fixture::row(n, 60, 1.0, &fixture::spendable(60))).collect::<Vec<_>>());
    marspot::settings::set_for_thread(marspot::settings::parse(""));
    (dir, env)
}

fn codex_row(profile: Option<u8>, parent: Option<u64>) -> Kept {
    Kept { name: None, cwd: "/w/proj".into(), agent: "codex".into(), profile, model: None, sid: Some(91), extra: Extra { parent, shadow: parent.is_some(), ..Extra::default() } }
}

fn refusal(k: &Kept) -> Option<String> {
    match start_op(k, 91, young_shell()) {
        Ok(_) => None,
        Err(NoStart::Account(why)) => Some(why),
        Err(NoStart::Line) => panic!("no line for {k:?}"),
    }
}

/// A person's pane on the only home is opened again though its week is
/// used up and its credits would pay, as before the setting existed.
#[test]
fn kept_person_pane_default_home_week_used_reopens() {
    let _w = world("kept-person-default", &[]);
    assert_eq!(refusal(&codex_row(None, None)), None);
}

/// A person's pane among accounts that would all pay is never told of
/// the setting: it waits for a week as it always did.
#[test]
fn kept_person_pane_with_profiles_never_marked_paid() {
    let _w = world("kept-person-profiles", &[1, 2]);
    let why = refusal(&codex_row(None, None)).expect("every week is used up");
    assert!(!why.contains("paid credits"), "{why}");
}

/// A helper's shadow pane on the only home is not opened again where its
/// credits would pay and nobody chose them; the refusal says how to.
#[test]
fn kept_shadow_helper_pane_held_spendable_is_not_reopened() {
    let _w = world("kept-shadow-default", &[]);
    let why = refusal(&codex_row(None, Some(5))).expect("a helper's pane on held credits");
    assert!(why.contains("A helper could run on paid credits there (default)") && why.contains("Settings"), "{why}");
}

/// The same for a helper's shadow pane kept on a numbered account.
#[test]
fn kept_shadow_helper_pane_on_named_profile_held_spendable_is_not_reopened() {
    let _w = world("kept-shadow-named", &[2]);
    let why = refusal(&codex_row(Some(2), Some(5))).expect("a helper's pane on held credits");
    assert!(why.contains("A helper could run on paid credits there (P2)") && why.contains("Settings"), "{why}");
    assert_eq!(refusal(&codex_row(Some(2), None)), None, "a person's pane on P2 is opened again");
}
