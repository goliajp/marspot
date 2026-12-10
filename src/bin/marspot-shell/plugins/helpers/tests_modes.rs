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
            assert!(why.contains(raising(agent)), "the flag is named: {why}");
            assert!(why.contains(if parent.is_some() { "asks for permission" } else { "cannot read" }), "{why}");
        }
    }
    // what flags that lower leave unsaid is the parent's, or asks
    assert_eq!(own(Codex, "-s workspace-write", Some(Bypass)), Ok(("-s workspace-write -a on-request".into(), Some(Prompting))));
    assert_eq!(own(Codex, "-a on-request", Some(Prompting)), Ok(("-a on-request -s workspace-write".into(), Some(Prompting))));
    assert_eq!(own(Codex, "-a on-request", Some(Bypass)), Ok(("-a on-request -s danger-full-access".into(), Some(Prompting))));
    assert_eq!(own(Codex, "-a never", Some(Bypass)), Ok(("-a never -s danger-full-access".into(), Some(Bypass))));
    assert_eq!(own(Claude, "--permission-mode acceptEdits", Some(Bypass)), Ok(("--permission-mode acceptEdits".into(), Some(Prompting))));
    assert_eq!(own(Gemini, "--approval-mode auto_edit", Some(Bypass)), Ok(("--approval-mode auto_edit".into(), Some(Prompting))));
    assert_eq!(own(Kimi, "--yolo", Some(Bypass)), Ok(("--yolo".into(), Some(Prompting))), "kimi's --yolo still asks before a risky command");
    // modes that ask less than the agent's default go only under a bypass parent
    for (agent, mode) in [(Claude, "--permission-mode acceptEdits"), (Gemini, "--approval-mode auto_edit"), (Kimi, "--yolo")] {
        assert!(own(agent, mode, Some(Prompting)).unwrap_err().contains("fewer permission prompts"), "{mode}");
    }
    // raises however they are spelt
    for (agent, mode) in [(Claude, "--permission-mode=bypassPermissions"), (Claude, "--allow-dangerously-skip-permissions"), (Codex, "-a never -s danger-full-access"), (Codex, "--sandbox=danger-full-access"), (Gemini, "--approval-mode=yolo")] {
        assert!(own(agent, mode, Some(Prompting)).is_err(), "{mode}");
    }
    assert!(own(Codex, "-s don't", Some(Bypass)).is_err(), "a quote");
}

/// The flags a helper may be given, per agent: those that do not touch
/// permission pass under any parent; one that touches it in a way not
/// known, or one not known at all, is refused by name.
#[test]
fn helpers_mode_flags_pass_only_when_known() {
    let neutral = [
        (Claude, "--model claude-opus-5-5 --add-dir /x --append-system-prompt terse --verbose", "--permission-mode default"),
        (Claude, "--permission-mode plan", ""),
        (Codex, "-m gpt-6 --add-dir /x -i /a.png --search -c model_reasoning_effort=high --config=model_verbosity=low", "-a on-request -s workspace-write"),
        (Codex, "--full-auto", ""),
        (Codex, "-a untrusted -s read-only", ""),
        (Gemini, "-m gemini-3 --include-directories /x -s", "--approval-mode default"),
        (Kimi, "-m k3", ""),
    ];
    for (agent, mode, filled) in neutral {
        let want = if filled.is_empty() { mode.to_string() } else { format!("{mode} {filled}") };
        assert_eq!(own(agent, mode, Some(Prompting)), Ok((want, Some(Prompting))), "{agent:?} {mode}");
    }
    let refused = [
        (Claude, "--allowedTools Bash", "--allowedTools"),
        (Claude, "--allowed-tools=Bash", "--allowed-tools=Bash"),
        (Claude, "--mcp-config /x.json", "--mcp-config"),
        (Claude, "--permission-mode yolo", "--permission-mode yolo"),
        (Codex, "-c approval_policy=never", "-c approval_policy=…"),
        (Codex, "--config sandbox_mode=danger-full-access", "--config sandbox_mode=…"),
        (Codex, "-c sandbox_workspace_write.network_access=true", "-c sandbox_workspace_write.network_access=…"),
        (Codex, "-p work", "-p"),
        (Codex, "-sdanger-full-access", "-sdanger-full-access"),
        (Codex, "--dangerously-bypass-approvals-and-sandbox=1", "--dangerously-bypass-approvals-and-sandbox"),
        (Gemini, "--allowed-tools run_shell_command", "--allowed-tools"),
        (Gemini, "--policy /x", "--policy"),
        (Kimi, "--thinking", "--thinking"),
    ];
    // under a bypass parent too: what they do to the class cannot be told
    for parent in [Some(Bypass), Some(Prompting)] {
        for (agent, mode, named) in refused {
            let why = own(agent, mode, parent).unwrap_err();
            assert!(why.contains(named) && why.contains("is not allowed in a helper's mode"), "{agent:?} {mode}: {why}");
        }
    }
    // a settings file is given as a role, which reads it against the class;
    // leaving MCP servers out is neutral
    for parent in [Some(Bypass), Some(Prompting)] {
        for mode in ["--settings /x.json", "--setting-sources project", "--settings={}"] {
            let why = own(Claude, mode, parent).unwrap_err();
            assert!(why.contains("give the helper a role instead"), "{mode}: {why}");
        }
    }
    assert!(own(Claude, "--strict-mcp-config", Some(Prompting)).is_ok());
    assert!(own(Claude, "--strict-mcp-config=1", Some(Prompting)).is_err());
    // codex without approvals only without its sandbox
    for mode in ["-a never -s workspace-write", "-a never --sandbox read-only", "-s workspace-write -a never"] {
        assert!(own(Codex, mode, Some(Bypass)).unwrap_err().contains("-a never with sandbox"), "{mode}");
    }
    assert!(own(Claude, "--model", Some(Bypass)).unwrap_err().contains("needs a value"));
}

/// In a container codex always has full access: its approvals tell its
/// class, `never` under a bypass parent and `on-request` under any other.
#[test]
fn helpers_contained_mode_follows_the_parent_class() {
    for agent in AGENTS {
        assert_eq!(contained(agent, "auto", Some(Bypass)).unwrap(), ("auto".into(), Some(Bypass)));
        for parent in [Some(Prompting), None] {
            assert_eq!(contained(agent, "auto", parent).unwrap(), ("ask".into(), Some(Prompting)), "{agent:?}");
            assert!(contained(agent, raising(agent), parent).is_err(), "{agent:?}");
        }
    }
    let c = |mode: &str, parent| contained(Codex, mode, parent).map_err(|r| r.message);
    assert!(c("-a never", Some(Prompting)).is_err());
    assert_eq!(c("-a never", Some(Bypass)), Ok(("-a never".into(), Some(Bypass))));
    assert_eq!(c("-a on-request", Some(Prompting)), Ok(("-a on-request".into(), Some(Prompting))));
    assert_eq!(c("-m gpt-6", Some(Bypass)), Ok(("-m gpt-6 -a never".into(), Some(Bypass))));
    assert_eq!(c("-m gpt-6", Some(Prompting)), Ok(("-m gpt-6 -a on-request".into(), Some(Prompting))));
    assert_eq!(c("-m gpt-6", None), Ok(("-m gpt-6 -a on-request".into(), Some(Prompting))));
    // its own sandbox may only be the container's, under any parent
    assert_eq!(c("-s danger-full-access", Some(Prompting)), Ok(("-s danger-full-access -a on-request".into(), Some(Prompting))));
    for mode in ["-s workspace-write", "--full-auto"] {
        assert!(c(mode, Some(Bypass)).unwrap_err().contains("the container is the sandbox"), "{mode}");
    }
    assert!(c("-c approval_policy=never", Some(Bypass)).unwrap_err().contains("is not allowed"));
    let claude = contained(Claude, "--model m", Some(Prompting)).unwrap();
    assert_eq!(claude, ("--model m --permission-mode default".into(), Some(Prompting)));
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

/// A stop at its agent's own permission prompt tells the parent that
/// the helper waits for a permission answer; a stop at any other prompt,
/// or one whose screen was not read, that it waits for input.
#[test]
fn helpers_notice_of_a_wait_for_permission() {
    let h = crate::plugins::helpers::tests::delivered(Codex);
    let path = Path::new("/state/helpers/1/result.md");
    let asks = "  Would you like to run the following command?\n\n  $ make clean\n\n› 1. Yes, proceed (y)\n  2. No (esc)\n";
    let t = notify::text("spg#5521", &h, Stop::Blocked, path, None, Some(asks), None);
    assert!(t.starts_with("[marspot helper notice] helper #5521 is waiting for a permission answer in its pane. Helper \"spg#5521\""), "{t}");
    assert!(t.contains("answer it with PaneSend"));
    for other in [Some("  Select a model\n› 1. gpt-6\n  2. gpt-6-mini\n"), None] {
        let t = notify::text("spg#5521", &h, Stop::Blocked, path, None, other, None);
        assert!(t.starts_with("[marspot helper notice] helper #5521 is waiting for input in its pane. Helper"), "{t}");
    }
    let idle = notify::text("spg#5521", &h, Stop::Idle, path, None, None, None);
    assert!(!idle.contains("is waiting for"));
    assert_eq!(notify::waiting_line("plain", true), "helper #plain is waiting for a permission answer in its pane.");
    assert_eq!(notify::waiting_line("plain", false), "helper #plain is waiting for input in its pane.");
}

/// marspot sends a helper's notice in the helper's own class, the one it
/// was started in, as recorded: never in marspot's bypass class.
#[test]
fn helpers_notice_is_sent_in_the_helpers_class() {
    use marspot_peer::json::{self, Value};
    for class in [Some(Bypass), Some(Prompting), None] {
        let line = crate::plugins::claudecode::heads_up::frame_line_from("/tmp/cc-socks/1.sock", "[marspot helper notice] done", class);
        let frame = json::parse(&line).unwrap();
        let content = frame.at(&["message", "content"]).and_then(Value::str).unwrap();
        let parsed = marspot_peer::envelope::parse(content).unwrap();
        assert_eq!(parsed.from_mode, class, "{content}");
        assert_eq!(parsed.from_name.as_deref(), Some("marspot"));
    }
    // the class a helper starts in is written down and read back with it
    let st = crate::plugins::helpers::tests::started(9, "claude", Codex);
    for class in [Some(Bypass), Some(Prompting), None] {
        let st = crate::plugins::helpers::table::Started { class, ..st.clone() };
        let kv = st.kv();
        let back = crate::plugins::helpers::table::Started::of(&|k| kv.iter().find(|(key, _)| *key == k).map(|(_, v)| v.clone())).unwrap();
        assert_eq!(back.class, class);
    }
}

#[test]
fn helpers_codex_effort_is_bound_to_the_thread_only() {
    let (mut flags, _) = own_flags(Codex, "-m gpt-6.2-astra --config=model_reasoning_effort=high -c model_reasoning_effort=medium", Some(Prompting)).unwrap();
    assert_eq!(super::allow::take_effort(&mut flags).as_deref(), Some("medium"));
    assert_eq!(flags.join(" "), "-m gpt-6.2-astra -a on-request -s workspace-write");
    assert_eq!(super::allow::take_effort(&mut flags), None);
}

/// claude's own `auto` permission mode is switched off: refused however
/// it is spelt, under every parent and in a container; marspot's mode
/// `auto`, which follows the parent, still goes.
#[test]
fn helpers_mode_claude_auto_permission_mode_is_switched_off() {
    for mode in ["--permission-mode auto", "--permission-mode=auto", "--model m --permission-mode auto"] {
        for parent in [Some(Bypass), Some(Prompting), None] {
            let why = own(Claude, mode, parent).unwrap_err();
            assert!(why.contains("switched off by the owner's decision"), "{mode} {parent:?}: {why}");
            assert!(why.contains("use the parent pane's class instead"), "{why}");
            assert!(contained(Claude, mode, parent).unwrap_err().message.contains("switched off"), "{mode} contained");
        }
    }
    assert_eq!(own(Claude, "auto", Some(Bypass)), Ok(("--permission-mode bypassPermissions".into(), Some(Bypass))));
    assert_eq!(own(Claude, "auto", Some(Prompting)), Ok(("--permission-mode default".into(), Some(Prompting))));
    assert_eq!(contained(Claude, "auto", Some(Bypass)).unwrap(), ("auto".into(), Some(Bypass)));
}
