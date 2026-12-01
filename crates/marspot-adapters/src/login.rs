//! Whether a pane is in an agent's login flow, from what can be read
//! without a person at it: the agent's own session record, a login
//! process in the pane, and the wording of the login screens as each
//! CLI carries it in its own text.
//!
//! Taken generously: a pane wrongly read as logging in is left where it
//! is for a while; one wrongly read as not logging in can be moved away
//! from under the person while they log in.

use crate::claude::text::{top_level_str, unix_of_iso};

/// How long after a login ends the pane still counts as logging in:
/// the person may be about to use the account they just logged in to.
pub const AFTER_LOGIN_S: i64 = 120;

/// A login started and never seen to end stops counting this long
/// after it started: an abandoned one leaves no record of its end.
pub const LONGEST_LOGIN_S: i64 = 900;

/// The newest login a session record shows: when it was asked for and
/// when it ended, unix seconds, each when the record has it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flow {
    pub started: Option<i64>,
    pub ended: Option<i64>,
}

impl Flow {
    /// Since when the pane counts as logging in at `now`, if it does.
    pub fn since(self, now: i64) -> Option<i64> {
        match (self.started, self.ended) {
            (Some(s), e) if e.is_none_or(|e| s > e) => (now - s < LONGEST_LOGIN_S).then_some(s),
            (s, Some(e)) => (now - e < AFTER_LOGIN_S).then(|| s.filter(|s| *s <= e).unwrap_or(e)),
            _ => None,
        }
    }
}

/// claude's newest `/login` in the tail of its session record.  A
/// `/login` typed while a turn runs is queued first (a `queue-operation`
/// record whose content is `/login`); one that has run leaves a user
/// record naming the command, followed by what it printed.  The same
/// words inside a tool's output or a reply are not a login.
pub fn claude_records(tail: &str) -> Option<Flow> {
    let mut flow = Flow::default();
    for line in tail.lines().rev() {
        if flow.ended.is_none() && is_login_run(line) {
            flow.ended = top_level_str(line, "timestamp").and_then(unix_of_iso);
        } else if flow.started.is_none() && is_login_queued(line) {
            flow.started = top_level_str(line, "timestamp").and_then(unix_of_iso);
        }
        if flow.started.is_some() && flow.ended.is_some() {
            break;
        }
    }
    (flow != Flow::default()).then_some(flow)
}

/// A user record whose own text is the `/login` command; parsed only
/// when the words are in the line at all.
fn is_login_run(line: &str) -> bool {
    if !line.contains("<command-name>/login</command-name>") || top_level_str(line, "type") != Some("user") {
        return false;
    }
    let Ok(v) = marspot_json::parse(line) else { return false };
    v.at(&["message", "content"]).and_then(|c| c.str()).is_some_and(|c| c.starts_with("<command-name>/login</command-name>"))
}

fn is_login_queued(line: &str) -> bool {
    top_level_str(line, "type") == Some("queue-operation")
        && top_level_str(line, "operation") == Some("enqueue")
        && top_level_str(line, "content").is_some_and(|c| c == "/login" || c.starts_with("/login "))
}

/// Whether `argv` runs `agent`'s own login: `claude auth login` or
/// `claude setup-token`, `codex login`, `kimi login`.  gemini has no
/// login command; it logs in inside its own screen.
pub fn login_argv(agent: &str, argv: &[String]) -> bool {
    let name = argv.first().map(|a| a.rsplit('/').next().unwrap_or(a));
    if name != Some(agent) {
        return false;
    }
    let args = &argv[1..];
    match agent {
        "claude" => args.windows(2).any(|w| w[0] == "auth" && w[1] == "login") || args.iter().any(|a| a == "setup-token"),
        "codex" | "kimi" => args.first().is_some_and(|a| a == "login"),
        _ => false,
    }
}

/// The lines each agent's login screens start with, in the CLI's own
/// words.  claude's are read off its login screens; codex's and
/// gemini's off the text their binaries carry, their layout not yet
/// recorded from a real login.  kimi logs in only through `kimi login`.
fn screen_lines(agent: &str) -> &'static [&'static str] {
    match agent {
        "claude" => &[
            "Select login method:",
            "Paste code here if prompted",
            "Browser didn't open? Use the URL below to sign in",
            "Waiting for you to sign in with your browser",
            "Opening browser to sign in",
        ],
        "codex" => &["Sign in with ChatGPT to use Codex"],
        "gemini" => &["How would you like to authenticate for this project?", "Waiting for authentication..."],
        _ => &[],
    }
}

/// Whether `screen` shows one of `agent`'s login screens: a line that
/// starts, past a frame's border and a cursor mark, with that screen's
/// wording.  The same words inside a conversation line do not count.
pub fn login_screen(agent: &str, screen: &str) -> bool {
    let wanted = screen_lines(agent);
    screen.lines().any(|l| {
        let l = l.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '│' | '┃' | '|' | '╭' | '╰' | '❯' | '>' | '⠋'));
        wanted.iter().any(|w| l.starts_with(w))
    })
}

#[cfg(test)]
#[path = "login_tests.rs"]
mod tests;
