use super::*;

const SESSION: &str = include_str!("claude/fixtures/login_session.jsonl");
const SCREENS: &str = include_str!("claude/fixtures/login_screens.txt");

fn screen(name: &str) -> &'static str {
    let head = format!("=== {name}\n");
    let at = SCREENS.find(&head).unwrap() + head.len();
    let rest = &SCREENS[at..];
    &rest[..rest.find("=== ").unwrap_or(rest.len())]
}

fn args(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| w.to_string()).collect()
}

/// A `/login` queued while a turn ran, then run, then done: the pane
/// logs in from the queueing on, and for two minutes after the end.
#[test]
fn a_login_in_the_record_counts_from_its_queueing_to_two_minutes_after_it_ends() {
    let queued = unix_of_iso("2026-01-10T09:00:00.300Z").unwrap();
    let ended = unix_of_iso("2026-01-10T09:00:37.000Z").unwrap();
    let first = SESSION.lines().next().unwrap();
    let only_queued = claude_records(first).unwrap();
    assert_eq!(only_queued, Flow { started: Some(queued), ended: None, cancelled: false });
    assert_eq!(only_queued.over(), None);
    assert_eq!(only_queued.since(queued + 30), Some(queued), "the person is in the browser");
    assert_eq!(only_queued.since(queued + LONGEST_LOGIN_S), None, "an abandoned login stops counting");

    let flow = claude_records(SESSION).unwrap();
    assert_eq!(flow, Flow { started: Some(queued), ended: Some(ended), cancelled: false });
    assert_eq!(flow.over(), Some(ended));
    assert_eq!(flow.since(ended + 1), Some(queued));
    assert_eq!(flow.since(ended + AFTER_LOGIN_S - 1), Some(queued));
    assert_eq!(flow.since(ended + AFTER_LOGIN_S), None);
}

/// A `/login` run at an idle prompt is not queued first: only its end
/// is in the record.  A login earlier than the last end counts from
/// that end; one queued after it is a new login.
#[test]
fn a_login_seen_only_by_its_end_counts_from_that_end() {
    let end_only: String = SESSION.lines().skip(4).collect::<Vec<_>>().join("\n");
    let ended = unix_of_iso("2026-01-10T09:00:37.000Z").unwrap();
    let flow = claude_records(&end_only).unwrap();
    assert_eq!(flow, Flow { started: None, ended: Some(ended), cancelled: false });
    assert_eq!(flow.since(ended + 5), Some(ended));

    let again = format!("{SESSION}{}\n", SESSION.lines().next().unwrap().replace("09:00:00.300Z", "09:10:00.000Z"));
    let flow = claude_records(&again).unwrap();
    assert!(flow.started > flow.ended && flow.over().is_none());
    assert_eq!(flow.since(ended + 3_600), None, "the new one is older than the longest login by then");
    assert!(flow.since(unix_of_iso("2026-01-10T09:11:00Z").unwrap()).is_some());
}

/// A `/login` the person cancelled is over at once: no account was
/// logged in to.  One queued after it is a new login.
#[test]
fn a_cancelled_login_is_over_at_once() {
    let ended = unix_of_iso("2026-01-10T09:00:37.000Z").unwrap();
    let cancelled = SESSION.replace("Login successful", "Login interrupted");
    let flow = claude_records(&cancelled).unwrap();
    assert!(flow.cancelled && flow.over() == Some(ended));
    assert_eq!(flow.since(ended + 1), None);
    // the same words in a tool's output or a reply after the command
    // are not what it printed
    let run_then = |after: &str| format!("{}\n{after}\n", SESSION.lines().take(6).collect::<Vec<_>>().join("\n"));
    let tool = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"<local-command-stdout>Login interrupted</local-command-stdout>"}]},"timestamp":"2026-01-10T09:00:38Z"}"#;
    let said = r#"{"type":"assistant","message":{"role":"assistant","content":"<local-command-stdout>Login interrupted</local-command-stdout>"},"timestamp":"2026-01-10T09:00:38Z"}"#;
    for after in [tool, said] {
        assert!(!claude_records(&run_then(after)).unwrap().cancelled, "{after}");
    }
    let again = format!("{cancelled}{}\n", SESSION.lines().next().unwrap().replace("09:00:00.300Z", "09:01:00.000Z"));
    let queued = unix_of_iso("2026-01-10T09:01:00Z").unwrap();
    assert_eq!(claude_records(&again).unwrap().since(queued + 5), Some(queued), "logging in again");
}

/// Records that name no login, and the same words inside a message.
#[test]
fn no_login_in_the_record_is_none() {
    let rest: String = SESSION.lines().skip(1).take(3).collect::<Vec<_>>().join("\n");
    assert_eq!(claude_records(&rest), None);
    let typed = r#"{"type":"user","message":{"role":"user","content":"type /login when it asks"},"timestamp":"2026-01-10T09:00:00Z"}"#;
    assert_eq!(claude_records(typed), None);
    // a tool that read a session record, and a reply quoting the command
    let tool = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"<command-name>/login</command-name>\n<command-args></command-args>"}]},"timestamp":"2026-01-10T09:00:00Z"}"#;
    assert_eq!(claude_records(tool), None);
    let quoted = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"{\"type\":\"user\",\"message\":{\"content\":\"<command-name>/login</command-name>\"}}"}]},"timestamp":"2026-01-10T09:00:00Z"}"#;
    assert_eq!(claude_records(quoted), None);
    let said = r#"{"type":"assistant","message":{"role":"assistant","content":"<command-name>/login</command-name> ends a login"},"timestamp":"2026-01-10T09:00:00Z"}"#;
    assert_eq!(claude_records(said), None);
    let other = r#"{"type":"queue-operation","operation":"enqueue","timestamp":"2026-01-10T09:00:00Z","content":"/logout"}"#;
    assert_eq!(claude_records(other), None);
}

#[test]
fn a_login_process_is_read_off_its_arguments() {
    assert!(login_argv("claude", &args(&["/usr/local/bin/claude", "auth", "login"])));
    assert!(login_argv("claude", &args(&["claude", "setup-token"])));
    assert!(!login_argv("claude", &args(&["claude", "auth", "status", "--json"])));
    assert!(!login_argv("claude", &args(&["claude", "--resume", "u", "--", "auth login"])));
    assert!(login_argv("codex", &args(&["codex", "login", "--device-auth"])));
    assert!(!login_argv("codex", &args(&["codex", "resume", "t-1", "login"])));
    assert!(login_argv("kimi", &args(&["kimi", "login"])));
    assert!(!login_argv("gemini", &args(&["gemini", "login"])), "gemini logs in inside its screen");
    assert!(!login_argv("claude", &args(&["codex", "login"])), "another agent's");
    assert!(!login_argv("claude", &[]));
}

#[test]
fn claudes_login_screens_are_read_and_the_same_words_in_a_conversation_are_not() {
    for name in ["method", "paste", "waiting"] {
        assert!(login_screen("claude", screen(name)), "{name}");
    }
    assert!(!login_screen("claude", screen("quoted")));
    assert!(!login_screen("claude", screen("prompt")));
    assert!(!login_screen("kimi", screen("method")), "kimi has no login screen of its own");
}
