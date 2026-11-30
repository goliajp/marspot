use super::*;

/// claude's first screen in a directory it was never trusted in, as a
/// real claude drew it (the helpers' recorded screen).
const CLAUDE: &str = "\
 Accessing workspace:

 @DIR@

 Quick safety check: Is this a project you created or one you trust? (Like your own code, a well-known open source
 project, or work from your team). If not, take a moment to review what's in this folder first.

 Claude Code'll be able to read, edit, and execute files here.

 Security guide

 ❯ No, exit
   Yes, I trust this folder

 Enter to confirm · Esc to cancel
";

const BYPASS: &str = "\
 WARNING: Claude Code running in Bypass Permissions mode

 In Bypass Permissions mode, Claude Code will not ask for your approval before running potentially dangerous commands.

 By proceeding, you accept all responsibility for actions taken while running in Bypass Permissions mode.

 https://code.claude.com/docs/en/security

 ❯ No, exit
   Yes, I accept

 Enter to confirm · Esc to cancel
";

fn work(tag: &str) -> (std::path::PathBuf, String) {
    let dir = std::env::temp_dir().join(format!("kept-trust-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let real = std::fs::canonicalize(&dir).unwrap().display().to_string();
    (dir, real)
}

#[test]
fn kept_the_trust_dialog_for_the_pane_s_own_directory_is_answered_only_when_allowed() {
    let (dir, real) = work("own");
    let screen = CLAUDE.replace("@DIR@", &real);
    assert_eq!(step(&screen, None, &dir, true), Step::Press(Press::Down), "moved off No first");
    let on_yes = screen.replace("❯ No", "  No").replace("  Yes,", "❯ Yes,");
    assert_eq!(step(&on_yes, None, &dir, true), Step::Press(Press::Enter));
    assert_eq!(step(&screen, None, &dir, false), Step::Tell, "no opt-in: the starter is told");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn kept_no_other_directory_and_no_other_dialog_is_answered() {
    let (dir, real) = work("other");
    for other in [format!("{real}/sub"), "/".into(), format!("{real}x")] {
        assert_eq!(step(&CLAUDE.replace("@DIR@", &other), None, &dir, true), Step::Tell, "{other}");
    }
    assert_eq!(step(&CLAUDE.replace("@DIR@", &real), None, &dir.join("sub"), true), Step::Tell);
    assert_eq!(step(BYPASS, None, &dir, true), Step::Wait, "bypass is never ours to accept");
    assert_eq!(step("$ claude\n", None, &dir, true), Step::Wait);
    assert_eq!(step("> hello\n────\n❯ \n────\n", Some(""), &dir, true), Step::Done, "past its first screens");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn kept_the_starter_is_told_which_pane_waits() {
    let t = told(By::Keeper, false, "4321", "/w/x");
    assert!(t.starts_with("kept pane #4321 is waiting at the folder trust dialog"), "{t}");
    assert!(t.contains("--trust-dir"));
    assert!(told(By::Open, true, "4321", "/w/x").contains("another directory"));
}

#[test]
fn kept_a_later_trust_dir_watch_replaces_one_still_waiting_without_it() {
    let mut w = Watched::default();
    let first = w.admit(7, false).expect("first watch of the pane");
    let upgraded = w.admit(7, true).expect("an allow watch replaces a waiting one without");
    assert!(!w.current(7, first) && w.current(7, upgraded), "the first watch stands down");
    assert_eq!(w.admit(7, true), None, "a second allow watch is dropped");
    assert_eq!(w.admit(7, false), None, "a watch without the opt-in never replaces");
    w.release(7, first);
    assert!(w.current(7, upgraded), "the stood-down watch's release leaves the new one");
    w.release(7, upgraded);
    assert!(w.admit(7, false).is_some(), "released: the pane can be watched again");
}

#[test]
fn kept_trust_watches_stay_capped() {
    let mut w = Watched::default();
    for sid in 0..MAX_WATCHES as u64 {
        assert!(w.admit(sid, false).is_some());
    }
    assert_eq!(w.admit(999, true), None, "full: a new pane is not watched");
    assert!(w.admit(0, true).is_some(), "an upgrade of a watched pane does not grow the set");
}
