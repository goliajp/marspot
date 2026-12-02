//! The login detector against screens recorded from the real CLIs, one
//! fixture per recorded step, masked (`bin/_login_fixtures.py`).  Each
//! frame carries the reading it must get: `.` no login, `L` a login
//! under way, `D` a login just done.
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
    for (at, m) in text.match_indices("/Users/") {
        if !text[at + m.len()..].starts_with("user") {
            found.push("home path".into());
        }
    }
    if text.contains("/var/folders/") {
        found.push("temporary path".into());
    }
    found
}

#[test]
fn no_fixture_carries_an_address_an_id_a_code_or_a_home_path() {
    let planted = "x a.b@corp.example.org 123e4567-e89b-12d3-a456-426614174000 \
        https://h/a?code=abc&state=s1 /Users/someone/x /private/var/folders/ab/cd/T/x \
        abcdefghijklmnopqrstuvwxyzABCDEF0123";
    let kinds: Vec<String> = leaks(planted).iter().map(|l| l.split(' ').next().unwrap().to_string()).collect();
    for kind in ["email", "uuid", "param", "home", "temporary", "long"] {
        assert!(kinds.iter().any(|k| k == kind), "the scan finds a planted {kind}: {kinds:?}");
    }
    let mut masked = 0;
    for r in &RECS {
        assert!(r.text.len() > 1_000, "{}: a fixture is there to scan", r.name);
        assert_eq!(leaks(r.text), Vec::<String>::new(), "{}", r.name);
        masked += r.text.matches("[masked]").count();
    }
    assert!(masked > 0, "the masking left its marks");
}
