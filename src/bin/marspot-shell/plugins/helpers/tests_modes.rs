use std::path::Path;

use marspot_peer::control::AgentKind::{self, Claude, Codex, Gemini, Kimi};
use marspot_peer::envelope::Mode::{self, Bypass, Prompting};

use super::{by_result, contained, own_flags};
use crate::plugins::helpers::notify::{self, Stop};

const AGENTS: [AgentKind; 4] = [Claude, Codex, Gemini, Kimi];

fn own(agent: AgentKind, mode: &str, parent: Option<Mode>) -> Result<(String, Option<Mode>), String> {
    own_flags(agent, mode, parent).map(|(f, c)| (f.join(" "), c)).map_err(|r| r.message)
}

/// A flag set that runs each agent without asking, given as the mode.
fn raising(agent: AgentKind) -> &'static str {
    match agent {
        Claude => "--dangerously-skip-permissions",
        Codex => "--yolo",
        Gemini => "-y",
        Kimi => "--auto",
    }
}

/// Mode left out (`auto`), per agent and parent class: the flags the
/// helper runs with and the class it is reported in.
#[test]
fn helpers_mode_follows_the_parent_class() {
    let bypass = [
        (Claude, "--permission-mode bypassPermissions"),
        (Codex, "-a never -s danger-full-access"),
        (Gemini, "--approval-mode yolo"),
        (Kimi, "--auto"),
    ];
    for (agent, flags) in bypass {
        assert_eq!(own(agent, "auto", Some(Bypass)), Ok((flags.to_string(), Some(Bypass))), "{agent:?}");
    }
    let asking = [
        (Claude, "--permission-mode default"),
        (Codex, "-a on-request -s workspace-write"),
        (Gemini, "--approval-mode default"),
        (Kimi, ""),
    ];
    // a parent that asks, and one whose class cannot be read
    for parent in [Some(Prompting), None] {
        for (agent, flags) in asking {
            assert_eq!(own(agent, "auto", parent), Ok((flags.to_string(), Some(Prompting))), "{agent:?} {parent:?}");
        }
    }
}

/// A mode asked for lowers the class below the parent's, never raises
/// it: `ask`, or flags that ask, go under any parent; flags that run
/// without asking go only under a bypass parent.
#[test]
fn helpers_mode_asked_for_lowers_but_never_raises() {
    for agent in AGENTS {
        for parent in [Some(Bypass), Some(Prompting), None] {
            assert_eq!(own(agent, "ask", parent).unwrap().1, Some(Prompting), "{agent:?} {parent:?}");
        }
        assert_eq!(own(agent, raising(agent), Some(Bypass)).unwrap().1, Some(Bypass), "{agent:?}");
        for parent in [Some(Prompting), None] {
            let why = own(agent, raising(agent), parent).unwrap_err();
            assert!(why.contains("never runs with more permission than the pane that started it"), "{agent:?}: {why}");
            assert!(why.contains(if parent.is_some() { "asks for permission" } else { "cannot read" }), "{why}");
        }
    }
    // flags that lower, under a bypass parent: what they leave unsaid is the parent's
    assert_eq!(own(Codex, "-s workspace-write", Some(Bypass)), Ok(("-s workspace-write -a never".into(), Some(Prompting))));
    assert_eq!(own(Codex, "-a on-request", Some(Prompting)), Ok(("-a on-request -s workspace-write".into(), Some(Prompting))));
    assert_eq!(own(Codex, "-c sandbox_mode=danger-full-access", Some(Prompting)), Ok(("-c sandbox_mode=danger-full-access -a on-request".into(), Some(Prompting))));
    assert_eq!(own(Claude, "--permission-mode acceptEdits", Some(Bypass)), Ok(("--permission-mode acceptEdits".into(), Some(Prompting))));
    assert_eq!(own(Claude, "--add-dir /x", Some(Prompting)), Ok(("--add-dir /x --permission-mode default".into(), Some(Prompting))));
    assert_eq!(own(Gemini, "--approval-mode auto_edit", Some(Bypass)), Ok(("--approval-mode auto_edit".into(), Some(Prompting))));
    // kimi's --yolo still asks before a risky command
    assert_eq!(own(Kimi, "--yolo", Some(Prompting)), Ok(("--yolo".into(), Some(Prompting))));
    // raises however they are spelt
    for (agent, mode) in [(Claude, "--permission-mode=bypassPermissions"), (Claude, "--allow-dangerously-skip-permissions"), (Codex, "-a never -s danger-full-access"), (Codex, "-c approval_policy=never --sandbox=danger-full-access"), (Gemini, "--approval-mode=yolo")] {
        assert!(own(agent, mode, Some(Prompting)).is_err(), "{mode}");
    }
    // a codex profile decides what this side cannot read: not under a parent that asks
    assert!(own(Codex, "-p work", Some(Prompting)).is_err());
    assert_eq!(own(Codex, "-p work", Some(Bypass)).unwrap().1, None);
    assert!(own(Codex, "-s don't", Some(Bypass)).is_err(), "a quote");
}

/// In a container codex always has full access: only its approvals
/// tell its class.  A parent that asks gets a helper started in `ask`.
#[test]
fn helpers_contained_mode_follows_the_parent_class() {
    for agent in AGENTS {
        assert_eq!(contained(agent, "auto", Some(Bypass)).unwrap(), ("auto".into(), Some(Bypass)));
        for parent in [Some(Prompting), None] {
            assert_eq!(contained(agent, "auto", parent).unwrap(), ("ask".into(), Some(Prompting)), "{agent:?}");
            assert!(contained(agent, raising(agent), parent).is_err(), "{agent:?}");
        }
    }
    assert!(contained(Codex, "-a never", Some(Prompting)).is_err());
    assert_eq!(contained(Codex, "-a on-request", Some(Prompting)).unwrap().1, Some(Prompting));
}

/// Questions go by the result file to a claude parent unless the helper
/// is known to be in the parent's class.
#[test]
fn helpers_questions_by_result_unless_in_the_parents_class() {
    assert!(!by_result("claude", Some(Bypass), Some(Bypass)));
    assert!(!by_result("claude", Some(Prompting), Some(Prompting)));
    assert!(by_result("claude", Some(Prompting), Some(Bypass)));
    assert!(by_result("claude", Some(Prompting), None));
    assert!(by_result("claude", None, Some(Bypass)));
    assert!(!by_result("codex", Some(Prompting), Some(Bypass)), "only claude holds messages");
}

/// A stop at a prompt tells the parent first that the helper waits for
/// a permission answer; other stops do not say so.
#[test]
fn helpers_notice_of_a_wait_for_permission() {
    let h = crate::plugins::helpers::tests::delivered(Codex);
    let path = Path::new("/state/helpers/1/result.md");
    let t = notify::text("spg#5521", &h, Stop::Blocked, path, None, Some("❯ 1. Yes\n  2. No"), None);
    assert!(t.starts_with("[marspot helper notice] helper #5521 is waiting for a permission answer in its pane. Helper \"spg#5521\""), "{t}");
    assert!(t.contains("answer it with PaneSend"));
    let idle = notify::text("spg#5521", &h, Stop::Idle, path, None, None, None);
    assert!(!idle.contains("waiting for a permission answer"));
    assert_eq!(notify::waiting_line("plain"), "helper #plain is waiting for a permission answer in its pane.");
}
