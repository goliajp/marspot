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
    /// The newest login ended without logging in: the person cancelled it.
    pub cancelled: bool,
}

impl Flow {
    /// When its newest login ended, if that one has.
    pub fn over(self) -> Option<i64> {
        self.ended.filter(|e| self.started.is_none_or(|s| s <= *e))
    }

    /// Since when the pane counts as logging in at `now`, if it does.
    pub fn since(self, now: i64) -> Option<i64> {
        match (self.started, self.ended) {
            (Some(s), e) if e.is_none_or(|e| s > e) => (now - s < LONGEST_LOGIN_S).then_some(s),
            // a cancelled one leaves no account to use: over at once
            (_, Some(_)) if self.cancelled => None,
            (s, Some(e)) => (now - e < AFTER_LOGIN_S).then(|| s.filter(|s| *s <= e).unwrap_or(e)),
            _ => None,
        }
    }
}

/// claude's newest `/login` in the tail of its session record.  A
/// `/login` typed while a turn runs is queued first (a `queue-operation`
/// record whose content is `/login`); one that has run leaves a user
/// record naming the command, followed by what it printed: "Login
/// successful", or "Login interrupted" for one the person cancelled.
/// The same words inside a tool's output or a reply are not a login.
pub fn claude_records(tail: &str) -> Option<Flow> {
    let mut flow = Flow::default();
    // what the nearest command after the line at hand printed
    let mut printed: Option<&str> = None;
    for line in tail.lines().rev() {
        if flow.ended.is_none() && is_login_run(line) {
            flow.ended = top_level_str(line, "timestamp").and_then(unix_of_iso);
            flow.cancelled = printed.is_some_and(|p| p.contains("Login interrupted"));
        } else if flow.ended.is_none() && is_command_output(line) {
            printed = Some(line);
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

/// A user record whose own text is what a command printed:
/// `<local-command-stdout>Login interrupted</local-command-stdout>`.
fn is_command_output(line: &str) -> bool {
    const OPEN: &str = "<local-command-stdout>";
    if !line.contains(OPEN) || top_level_str(line, "type") != Some("user") {
        return false;
    }
    let Ok(v) = marspot_json::parse(line) else { return false };
    v.at(&["message", "content"]).and_then(|c| c.str()).is_some_and(|c| c.starts_with(OPEN))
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
/// words, as read off real logins.  Only screens the CLI redraws away
/// when the login ends count: the words `codex login` and `kimi login`
/// print stay in the shell's scrollback after them, so those logins are
/// read off their processes.  gemini's "Waiting for authentication..."
/// stays too, as a history line; only its live box, which names the
/// keys that cancel it, counts.
fn screen_lines(agent: &str) -> &'static [&'static str] {
    match agent {
        "claude" => &[
            "Select login method:",
            "Opening browser to sign in",
            "Browser didn't open? Use the URL below to sign in",
            "Paste code here if prompted",
            "Waiting for you to sign in with your browser",
            "Finishing sign-in",
        ],
        "codex" => &["Choose how you want to use Codex.", "Sign in with ChatGPT to use Codex"],
        "gemini" => &[
            "How would you like to authenticate for this project?",
            "Opening authentication page in your browser.",
            "Waiting for authentication... (Press",
        ],
        _ => &[],
    }
}

/// The lines a finished login's screen starts with.
fn done_lines(agent: &str) -> &'static [&'static str] {
    match agent {
        "claude" => &["Login successful. Press Enter to continue"],
        _ => &[],
    }
}

/// What a pane's screen shows of a login.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    /// The login under way: a method to pick, a browser to finish in.
    Flow,
    /// The login just done, waiting for a key.
    Done,
}

/// What `screen` shows of `agent`'s login: a line, or a cell of a
/// framed box (a box drawn wider than the pane comes as one joined
/// line), that starts past its borders, cursor and spinner marks with
/// that screen's wording.  The same words inside a conversation line
/// do not count.
pub fn screen_state(agent: &str, screen: &str) -> Option<Screen> {
    let (flow, done) = (screen_lines(agent), done_lines(agent));
    let mut ended = false;
    for cell in screen.lines().flat_map(|l| l.split(['│', '┃'])).map(|c| c.trim_start_matches(is_mark)) {
        if flow.iter().any(|w| cell.starts_with(w)) {
            return Some(Screen::Flow);
        }
        ended |= done.iter().any(|w| cell.starts_with(w));
    }
    ended.then_some(Screen::Done)
}

/// Whether `screen` shows one of `agent`'s login screens, under way or
/// just done.
pub fn login_screen(agent: &str, screen: &str) -> bool {
    screen_state(agent, screen).is_some()
}

/// Borders, cursors, bullets and spinner frames before a screen's words:
/// box drawing and geometric shapes, dingbats (`✻ ✶ ✔ ❯`), braille.
/// claude's reply bullet `⏺` is not one: a reply is never a login.
fn is_mark(c: char) -> bool {
    c.is_whitespace() || matches!(c, '|' | '>' | '*' | '·' | 'ℹ' | '›') || matches!(c as u32, 0x2500..=0x25FF | 0x2700..=0x27BF | 0x2800..=0x28FF)
}

/// A login read off a pane's screen alone: since when, and when its
/// done screen was first seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenFlow {
    pub since: i64,
    pub done: Option<i64>,
}

impl ScreenFlow {
    /// The login after the screen showed `shown` at `now`.  One left
    /// without its done screen (cancelled, or its agent gone) is over at
    /// once; a done one counts two minutes past its done screen.
    pub fn next(prev: Option<ScreenFlow>, shown: Option<Screen>, now: i64) -> Option<ScreenFlow> {
        match (prev, shown) {
            (None, None) => None,
            (None, Some(s)) => Some(ScreenFlow { since: now, done: (s == Screen::Done).then_some(now) }),
            (Some(f), Some(Screen::Flow)) => Some(ScreenFlow { done: None, ..f }),
            (Some(f), Some(Screen::Done)) => Some(ScreenFlow { done: Some(f.done.unwrap_or(now)), ..f }),
            (Some(f), None) => f.done.is_some_and(|d| now - d < AFTER_LOGIN_S).then_some(f),
        }
    }
}

#[cfg(test)]
#[path = "login_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "login_rec_tests.rs"]
mod rec_tests;
