//! Acceptance 6: the host is a peer by its name.  `marspot-peer send`
//! to the host's name is kept in its inbox, and the host reaches a
//! Claude session by that session's name.  No app runs.

mod support;

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use support::Sandbox;

fn bin(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bin").join(name)
}

#[test]
fn embed_the_host_takes_messages_by_its_name_and_sends_by_a_session_s_name() {
    let sb = Sandbox::new();
    let mut h = sb.host();
    let out = Command::new(support::peer_bin())
        .args(["send", "--from", "tester", support::HOST, "hello", "there"])
        .env("HOME", sb.dir.join("home"))
        .env_remove("CLAUDE_CONFIG_DIR")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let got = h.wait_line(10, |l| l.starts_with("event Inbox"));
    assert!(got.contains("to: None"), "{got}");
    let got = h.cmd("inbox - 10");
    assert!(got.contains("|-|") && got.ends_with("|hello there"), "{got}");
    assert!(got.contains("tester"), "{got}");

    // a Claude session registered under the host's account directory
    let registry = sb.dir.join("home/.claude-profile-1/sessions");
    std::fs::create_dir_all(&registry).unwrap();
    let log = sb.dir.join("peer.log");
    let mut fake = Command::new(bin("_as-claude.sh"))
        .arg(bin("_peerbus_fake_claude.py"))
        .args([registry.to_str().unwrap(), "60", log.to_str().unwrap()])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let sent = loop {
        let a = h.cmd("send fake-claude-6a from the host");
        if a.starts_with("ok send") || Instant::now() > deadline {
            break a;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    assert!(sent.starts_with("ok send"), "{sent}");
    let deadline = Instant::now() + Duration::from_secs(10);
    let text = loop {
        let t = std::fs::read_to_string(&log).unwrap_or_default();
        if t.contains("from the host") || Instant::now() > deadline {
            break t;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let _ = fake.kill();
    let _ = fake.wait();
    assert!(text.contains("from the host"), "{text}");
    assert!(text.contains(&format!("from-name=\\\"{}\\\"", support::HOST)), "the message names the host: {text}");
}

fn turned(sb: &Sandbox, text: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        // a message is several lines in the log: its header, then its body
        if std::fs::read_to_string(sb.log()).unwrap_or_default().contains(text) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// RFC 4.5: a hosted session is on the peerbus as `<host>.<session>`;
/// `marspot-peer send` to that name, and `pane.send` through the host's
/// control socket, reach its agent's inbox.
#[test]
fn embed_a_hosted_session_is_reached_by_host_dot_session() {
    let sb = Sandbox::new();
    let mut h = sb.host();
    let id = h.start(&sb, "w1");
    h.wait_state(id, "AwaitingInput", 20);
    let to = format!("{}.w1", support::HOST);
    let deadline = Instant::now() + Duration::from_secs(10);
    let out = loop {
        let out = Command::new(support::peer_bin())
            .args(["send", "--from", "tester", &to, "hello", "session"])
            .env("HOME", sb.dir.join("home"))
            .env_remove("CLAUDE_CONFIG_DIR")
            .output()
            .unwrap();
        if out.status.success() || Instant::now() > deadline {
            break out;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(turned(&sb, "hello session"), "{:?}", sb.logged("turn"));

    let mut c = std::os::unix::net::UnixStream::connect(sb.state().join("control.sock")).unwrap();
    let req = format!("{{\"op\":\"pane.send\",\"args\":{{\"target\":\"{to}\",\"text\":\"through control\"}}}}\n");
    c.write_all(req.as_bytes()).unwrap();
    let mut answer = String::new();
    BufReader::new(&c).read_line(&mut answer).unwrap();
    assert!(answer.replace(' ', "").contains("\"ok\":true"), "{answer}");
    assert!(turned(&sb, "through control"), "{:?}", sb.logged("turn"));
    let log = std::fs::read_to_string(sb.log()).unwrap();
    assert!(log.contains(&format!("from-name=\"{}\"", support::HOST)), "sent as the host: {log}");
}
