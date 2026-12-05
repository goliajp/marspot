//! How a hosted session reaches marspot and is reached: the settings
//! and MCP files the library passes in place of the host's, the inbound
//! that goes through the host, and the control socket a session is
//! told, or not.  Stand-in agents only.

mod support;

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use support::{Host, Sandbox, kill9_gone};

/// Start session `name` with class word `class` (`p`, `p,via`, …) and
/// launch flags `args`; its id.
fn start_with(h: &mut Host, sb: &Sandbox, name: &str, class: &str, args: &str) -> u64 {
    let a = h.cmd(&format!("start {name} {} 1 1 {class} {args}", sb.work().display()));
    a.strip_prefix("ok start ").unwrap_or_else(|| panic!("{a}")).trim().parse().unwrap()
}

fn launch_file(sb: &Sandbox, id: u64, name: &str) -> PathBuf {
    sb.state().join(format!("embed/launch/{id}/{name}"))
}

/// The stand-in's start lines for session `id`: (pid, its arguments).
fn starts(sb: &Sandbox, id: u64) -> Vec<(String, String)> {
    let mark = launch_file(sb, id, "settings.json").to_string_lossy().into_owned();
    let mut out = Vec::new();
    for l in sb.logged("start").into_iter().filter(|l| l.contains(&mark)) {
        let mut parts = l.splitn(3, '\t').skip(1);
        out.push((parts.next().unwrap().to_string(), parts.next().unwrap().to_string()));
    }
    out
}

/// The first log line of `kind` from stand-in `pid` that `f` accepts,
/// within `secs`.
fn wait_log(sb: &Sandbox, kind: &str, pid: &str, secs: u64, f: impl Fn(&str) -> bool) -> String {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let prefix = format!("{kind}\t{pid}\t");
        if let Some(l) = sb.logged(kind).into_iter().find(|l| l.starts_with(&prefix) && f(l)) {
            return l;
        }
        assert!(Instant::now() < deadline, "no {kind} line of {pid}: {:?}", sb.logged(kind));
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// `marspot-peer send --from tester <to> <text>` from outside any
/// session, retried until the name is published.
fn send_outside(sb: &Sandbox, to: &str, text: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let out = Command::new(support::peer_bin())
            .args(["send", "--from", "tester", to, text])
            .env("HOME", sb.dir.join("home"))
            .env_remove("CLAUDE_CONFIG_DIR")
            .output()
            .unwrap();
        if out.status.success() {
            return;
        }
        assert!(Instant::now() < deadline, "{}", String::from_utf8_lossy(&out.stderr));
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Whether the stand-ins' log holds `text` within `secs`: a message's
/// body is on the lines after its turn's header.
fn log_has(sb: &Sandbox, text: &str, secs: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        if std::fs::read_to_string(sb.log()).unwrap_or_default().contains(text) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

fn read(p: &std::path::Path) -> String {
    std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// With the user's settings left out (`--setting-sources ""`) a session
/// still runs marspot's pane-name hooks beside the host's, its MCP file
/// holds the host's server and marspot's, its state is still followed,
/// and a settings key other than hooks is refused by name.  After its
/// process is lost the session comes back with its flags as given and
/// the files written again from the host's current ones.
#[test]
fn embed_a_session_without_the_user_s_settings_keeps_marspot_s_hooks_and_server() {
    let sb = Sandbox::new();
    let hs = sb.dir.join("host-settings.json");
    let hook = |n: &str| format!(r#"{{"matcher": "SendMessage", "hooks": [{{"type": "command", "command": "echo {n}"}}]}}"#);
    std::fs::write(&hs, format!(r#"{{"hooks": {{"PreToolUse": [{}]}}}}"#, hook("host-hook-1"))).unwrap();
    let hm = sb.dir.join("host-mcp.json");
    std::fs::write(&hm, r#"{"mcpServers": {"mine": {"command": "/usr/bin/true"}}}"#).unwrap();
    let mut h = sb.host();
    let mark = h.mark();
    let w2 = h.start(&sb, "w2");
    let flags = format!("--setting-sources= --settings {} --strict-mcp-config --mcp-config {}", hs.display(), hm.display());
    let w1 = start_with(&mut h, &sb, "w1", "p", &flags);
    for id in [w1, w2] {
        h.wait_state_from(mark, id, "AwaitingInput", 20);
    }
    let (pid1, args1) = starts(&sb, w1).remove(0);
    assert!(args1.contains("--permission-mode default --setting-sources  --strict-mcp-config --settings "), "{args1}");
    let settings = read(&launch_file(&sb, w1, "settings.json"));
    assert!(settings.contains("echo host-hook-1") && settings.contains("claude-hook"), "{settings}");
    let mcp = read(&launch_file(&sb, w1, "mcp.json"));
    assert!(mcp.contains("\"mine\"") && mcp.contains("\"marspot\""), "{mcp}");

    send_outside(&sb, "it-host.w2", "published");
    assert!(h.cmd(&format!("say {w1} next t1 FAKE-HOOK it-host.w2")).starts_with("ok say"));
    wait_log(&sb, "hook", &pid1, 20, |l| l.contains("host-hook-1"));
    let rewritten = wait_log(&sb, "hook", &pid1, 20, |l| l.contains("updatedInput"));
    assert!(rewritten.contains("uds:/tmp/cc-socks/ee-"), "the pane name became w2's address: {rewritten}");
    h.wait_state(w1, "AwaitingInput, tag: Some(\"t1\")", 20);

    let bad = sb.dir.join("bad-settings.json");
    std::fs::write(&bad, r#"{"hooks": {}, "permissions": {"allow": ["Bash"]}}"#).unwrap();
    let a = h.cmd(&format!("start w3 {} 1 1 p --settings {}", sb.work().display(), bad.display()));
    assert!(a.starts_with("err start") && a.contains("settings key permissions is not allowed"), "{a}");

    std::fs::write(&hs, format!(r#"{{"hooks": {{"PreToolUse": [{}]}}}}"#, hook("host-hook-2"))).unwrap();
    h.kill9();
    kill9_gone(sb.l3_pid(w1));
    kill9_gone(pid1.parse().unwrap());
    let mut h = sb.host();
    h.wait_line(30, |l| l.contains(&format!("SessionRestored {{ s: SessionId({w1}), how: Resumed }}")));
    let deadline = Instant::now() + Duration::from_secs(20);
    let again = loop {
        let again = starts(&sb, w1);
        if again.len() >= 2 || Instant::now() > deadline {
            break again;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(again.len(), 2, "the agent was started again: {again:?}");
    assert!(again[1].1.contains("--resume"), "{}", again[1].1);
    assert!(again[1].1.contains("--setting-sources  --strict-mcp-config --settings "), "{}", again[1].1);
    let settings = read(&launch_file(&sb, w1, "settings.json"));
    assert!(settings.contains("echo host-hook-2") && !settings.contains("host-hook-1"), "written again: {settings}");
    let record = read(&sb.state().join(format!("embed/sessions/{w1}.json")));
    assert!(record.contains(&format!("\"--settings\",\"{}\"", hs.display())), "the host's flags kept as given: {record}");
}

/// Without marspot's MCP server a session's MCP file leaves it out (and
/// with no server of the host's there is no file), its hooks stay, and
/// a message to it by name still arrives.
#[test]
fn embed_without_marspot_s_server_the_hooks_stay_and_messages_arrive() {
    let sb = Sandbox::new();
    let hm = sb.dir.join("host-mcp.json");
    std::fs::write(&hm, r#"{"mcpServers": {"mine": {"command": "/usr/bin/true"}}}"#).unwrap();
    let mut h = sb.host();
    let mark = h.mark();
    let w1 = start_with(&mut h, &sb, "w1", "p,nomcp", "");
    let w2 = start_with(&mut h, &sb, "w2", "p,nomcp", &format!("--mcp-config {}", hm.display()));
    for id in [w1, w2] {
        h.wait_state_from(mark, id, "AwaitingInput", 20);
    }
    assert!(!starts(&sb, w1)[0].1.contains("--mcp-config"), "{:?}", starts(&sb, w1));
    assert!(!launch_file(&sb, w1, "mcp.json").exists());
    let mcp = read(&launch_file(&sb, w2, "mcp.json"));
    assert!(mcp.contains("\"mine\"") && !mcp.contains("\"marspot\""), "{mcp}");
    for id in [w1, w2] {
        assert!(read(&launch_file(&sb, id, "settings.json")).contains("claude-hook"));
    }
    send_outside(&sb, "it-host.w1", "reaches-w1");
    assert!(log_has(&sb, "reaches-w1", 20));
}

#[path = "reach/inbound.rs"]
mod inbound;
