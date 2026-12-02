//! The login detector against screens recorded from the real CLIs, one
//! fixture per recorded step, masked (addresses, ids, codes, hosts, home
//! and temporary paths).  Each frame carries the reading it must get:
//! `.` no login, `L` a login under way, `D` a login just done.
use super::*;

struct Rec {
    agent: &'static str,
    name: &'static str,
    text: &'static str,
    want: &'static str,
}

const RECS: [Rec; 6] = [
    // the shell, the theme of a first run, the method, the browser, the
    // code, finishing, done
    Rec { agent: "claude", name: "claude-login", text: include_str!("fixtures/login/claude-login.txt"), want: "...LLLLLLLLLLLD" },
    // Esc on the code screen goes back to the method, still a login
    Rec { agent: "claude", name: "claude-login-cancel", text: include_str!("fixtures/login/claude-login-cancel.txt"), want: "...LLLLLLLLLLLL" },
    // the TUI's idle prompt, then its sign-in chooser, then the shell
    Rec { agent: "codex", name: "codex-tui", text: include_str!("fixtures/login/codex-tui.txt"), want: "...LLLLLLLLLLLLLLLLLLLLLLL." },
    // `codex login` prints into the shell: read off its process
    Rec { agent: "codex", name: "codex-login", text: include_str!("fixtures/login/codex-login.txt"), want: "........" },
    // the trust dialog, the live wait, the chooser, the browser prompt,
    // cancelled back to the chooser, then quit with the wait's history
    // line still on screen
    Rec { agent: "gemini", name: "gemini-auth", text: include_str!("fixtures/login/gemini-auth.txt"), want: "....LLLLLLLLLLLLLLLLL.." },
    // `kimi login` prints into the shell; the TUI's welcome asks for
    // /login but is no login
    Rec { agent: "kimi", name: "kimi-login", text: include_str!("fixtures/login/kimi-login.txt"), want: ".............." },
];

const AGENTS: [&str; 4] = ["claude", "codex", "gemini", "kimi"];

fn frames(text: &str) -> Vec<&str> {
    text.split("=== ").skip(1).map(|f| f.split_once('\n').map_or("", |(_, body)| body)).collect()
}

fn reading(s: Option<Screen>) -> char {
    match s {
        None => '.',
        Some(Screen::Flow) => 'L',
        Some(Screen::Done) => 'D',
    }
}

#[test]
fn every_recorded_frame_is_read_as_its_label_and_no_other_agent_reads_a_login_in_it() {
    for r in &RECS {
        let frames = frames(r.text);
        assert_eq!(frames.len(), r.want.len(), "{}: one label per frame", r.name);
        let got: String = frames.iter().map(|f| reading(screen_state(r.agent, f))).collect();
        assert_eq!(got, r.want, "{}", r.name);
        for other in AGENTS.into_iter().filter(|a| *a != r.agent) {
            let other_got: String = frames.iter().map(|f| reading(screen_state(other, f))).collect();
            assert!(!other_got.contains(['L', 'D']), "{} read as {other}: {other_got}", r.name);
        }
    }
}

/// The logins printed into a shell are read off the command line that
/// started them, as typed in the recording.
#[test]
fn the_recorded_login_commands_are_read_as_logins_and_the_tuis_are_not() {
    let mut typed: Vec<(&str, Vec<String>)> = Vec::new();
    for r in &RECS {
        for line in r.text.lines() {
            if let Some((_, cmd)) = line.split_once(" command ") {
                typed.push((r.agent, cmd.split_whitespace().map(str::to_string).collect()));
            }
        }
    }
    let logins: Vec<String> = typed.iter().filter(|(_, a)| AGENTS.iter().any(|ag| login_argv(ag, a))).map(|(_, a)| a.join(" ")).collect();
    let mut want = vec!["codex login", "codex login --device-auth", "kimi login"];
    let mut got: Vec<&str> = logins.iter().map(String::as_str).collect();
    got.sort();
    got.dedup();
    want.sort();
    assert_eq!(got, want);
    for agent in AGENTS {
        assert!(typed.iter().any(|(_, a)| a == &[agent.to_string()]), "{agent} started bare in a recording");
        assert!(!login_argv(agent, &[agent.to_string()]), "{agent} bare is no login");
    }
}

/// claude's first-run login read off the screen alone: in from the
/// method screen, held two minutes past the done screen whatever comes
/// after it; a cancelled one is over as soon as no login shows.
#[test]
fn a_screen_login_ends_two_minutes_past_success_and_at_once_when_cancelled() {
    let walk = |name: &str| {
        let r = RECS.iter().find(|r| r.name == name).unwrap();
        let mut flow = None;
        let mut at = 1_000;
        let mut since = Vec::new();
        for f in frames(r.text) {
            at += 1;
            flow = ScreenFlow::next(flow, screen_state("claude", f), at);
            since.push(flow.map(|f| f.since));
        }
        (flow, at, since)
    };
    let (flow, at, since) = walk("claude-login");
    assert_eq!(since[..3], [None; 3], "the shell and the theme are no login");
    assert!(since[3..].iter().all(|s| *s == Some(1_004)), "{since:?}");
    assert_eq!(flow.unwrap().done, Some(at));
    let prompt = "╭──╮\n│ > │\n╰──╯";
    let after = ScreenFlow::next(flow, screen_state("claude", prompt), at + 1);
    assert_eq!(after.map(|f| f.since), Some(1_004), "Enter pressed: still in it");
    assert!(ScreenFlow::next(after, None, at + AFTER_LOGIN_S - 1).is_some());
    assert_eq!(ScreenFlow::next(after, None, at + AFTER_LOGIN_S), None);

    let (flow, at, _) = walk("claude-login-cancel");
    assert_eq!(flow.unwrap().done, None, "back at the method after the cancel");
    let shell = frames(RECS[1].text)[0];
    assert_eq!(ScreenFlow::next(flow, screen_state("claude", shell), at + 1), None);
}


/// What the scan below looks for, each kind once.
fn leaks(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    runs(text, &mut found);
    for (at, _) in text.match_indices('@') {
        let local = text[..at].bytes().rev().take_while(|c| c.is_ascii_alphanumeric() || b"._%+-".contains(c)).count();
        let domain: String = text[at + 1..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-').collect();
        let addr = format!("{}@{domain}", &text[at - local..at]);
        if local > 0 && domain.contains('.') && addr != "user@example.com" {
            found.push(format!("email {addr}"));
        }
    }
    for key in ["code", "state", "client_id", "user_code", "code_challenge", "device_code", "access_token", "refresh_token", "id_token"] {
        for sep in ['?', '&'] {
            for (at, m) in text.match_indices(&format!("{sep}{key}=")) {
                let value: String = text[at + m.len()..].chars().take_while(|c| *c != '&' && !c.is_whitespace()).collect();
                if !value.starts_with("[masked]") && value != "true" {
                    found.push(format!("param {key}={value}"));
                }
            }
        }
    }
    codes(text, &mut found);
    hosts(text, &mut found);
    for (at, m) in text.match_indices("/Users/") {
        let name: String = text[at + m.len()..].chars().take_while(|c| !matches!(c, '/' | ' ' | '\n' | '"' | '\'' | ')' | '`')).collect();
        if name != "user" {
            found.push(format!("users /Users/{name}"));
        }
    }
    if text.contains("/home/") {
        found.push("linux-home path".into());
    }
    if text.contains("/var/folders/") {
        found.push("temporary path".into());
    }
    found
}

/// Runs of word characters: 32 or more long, or shaped as a UUID.
fn runs(text: &str, found: &mut Vec<String>) {
    let b = text.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'-';
    let mut i = 0;
    while i < b.len() {
        let mut j = i;
        while j < b.len() && word(b[j]) {
            j += 1;
        }
        if j - i >= 32 {
            found.push(format!("long run {}", &text[i..j]));
        }
        if j - i == 36 && text[i..j].split('-').map(str::len).eq([8, 4, 4, 4, 12]) {
            found.push(format!("uuid {}", &text[i..j]));
        }
        i = j.max(i + 1);
    }
}

/// A short device or one-time code shown after a prompt for one, on
/// the prompt's line or one of the two lines below it.
fn codes(text: &str, found: &mut Vec<String>) {
    const PROMPTS: [&str; 7] = ["one-time code", "enter code", "enter the code", "user code", "device code", "your code", "code:"];
    let lines: Vec<&str> = text.lines().collect();
    for (n, line) in lines.iter().enumerate() {
        let low = line.to_ascii_lowercase();
        let Some(end) = PROMPTS.iter().filter_map(|p| low.find(p).map(|at| at + p.len())).max() else { continue };
        let after = line[end..].trim_start_matches([':', ' ']);
        let below = lines[n + 1..].iter().take(2).copied();
        for token in std::iter::once(after).chain(below).filter_map(|l| l.split_whitespace().next()) {
            if code_shaped(token) {
                found.push(format!("code {token}"));
            }
        }
    }
}

/// Upper-case letters, digits and dashes, 4 to 20 long, with a digit
/// or at least six letters: `WXYZ-1234`, `K7Q2MD`.
fn code_shaped(t: &str) -> bool {
    let ok = (4..=20).contains(&t.len()) && t.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-');
    ok && (t.chars().any(|c| c.is_ascii_digit()) || t.chars().filter(char::is_ascii_alphabetic).count() >= 6)
}

/// The public sign-in and API hosts the CLIs show; any other host name
/// or address is the recording machine's or its network's.
const PUBLIC_HOSTS: [&str; 10] =
    ["example.com", "google.com", "googleapis.com", "openai.com", "chatgpt.com", "claude.ai", "anthropic.com", "kimi.ai", "geminicli.com", "github.com"];

/// Dotted host names with a top-level domain, and dotted IPv4
/// addresses, other than the public hosts and loopback.
fn hosts(text: &str, found: &mut Vec<String>) {
    const TLDS: [&str; 16] = ["com", "ai", "org", "net", "io", "jp", "dev", "app", "co", "me", "local", "lan", "internal", "home", "corp", "localdomain"];
    let text = text.replace("%2F", "/").replace("%2f", "/").replace("%3A", ":").replace("%3a", ":");
    let host_char = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '.';
    for token in text.split(|c: char| !host_char(c)).map(|t| t.trim_matches('.')).filter(|t| t.contains('.')) {
        let labels: Vec<&str> = token.split('.').collect();
        if labels.iter().any(|l| l.is_empty()) {
            continue;
        }
        let ipv4 = labels.len() == 4 && labels.iter().all(|l| l.len() <= 3 && l.bytes().all(|b| b.is_ascii_digit()));
        if ipv4 {
            if !matches!(token, "127.0.0.1" | "0.0.0.0") {
                found.push(format!("host {token}"));
            }
            continue;
        }
        let tld = labels[labels.len() - 1].to_ascii_lowercase();
        let public = PUBLIC_HOSTS.iter().any(|p| token == *p || token.ends_with(&format!(".{p}")));
        if TLDS.contains(&tld.as_str()) && !public {
            found.push(format!("host {token}"));
        }
    }
}

#[test]
fn no_fixture_carries_an_address_an_id_a_code_a_host_or_a_home_path() {
    let planted = "x a.b@corp.example.org 123e4567-e89b-12d3-a456-426614174000 \
        https://h/a?code=abc&state=s1 /Users/someone/x /private/var/folders/ab/cd/T/x \
        abcdefghijklmnopqrstuvwxyzABCDEF0123 /home/someone/x\n\
        Enter this one-time code (expires in 15 minutes)\n   WXYZ-1234\n\
        http://build-box.lan:8080/ http%3A%2F%2F10.0.4.7%3A9000";
    let kinds: Vec<String> = leaks(planted).iter().map(|l| l.split(' ').next().unwrap().to_string()).collect();
    for kind in ["email", "uuid", "param", "users", "linux-home", "temporary", "long", "code", "host"] {
        assert!(kinds.iter().any(|k| k == kind), "the scan finds a planted {kind}: {kinds:?}");
    }
    let hosts: Vec<String> = leaks(planted).into_iter().filter(|l| l.starts_with("host ")).collect();
    for h in ["corp.example.org", "build-box.lan", "10.0.4.7"] {
        assert!(hosts.iter().any(|l| l == &format!("host {h}")), "{h}: {hosts:?}");
    }
    assert_eq!(leaks("enter code: K7Q2MD"), ["code K7Q2MD"]);
    assert_eq!(leaks("/Users/username/x"), ["users /Users/username"], "only the placeholder itself");
    let clean = "/Users/user/x https://auth.openai.com/codex/device http://127.0.0.1:1455 user@example.com \
        Sign in with Device Code\n  Sign in from another device with a one-time code\n\n  3. Sign in another way";
    assert_eq!(leaks(clean), Vec::<String>::new());
    let mut masked = 0;
    for r in &RECS {
        assert!(r.text.len() > 1_000, "{}: a fixture is there to scan", r.name);
        assert_eq!(leaks(r.text), Vec::<String>::new(), "{}", r.name);
        masked += r.text.matches("[masked]").count();
    }
    assert!(masked > 0, "the masking left its marks");
}
