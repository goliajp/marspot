//! Acceptance 6: the host is a peer by its name.  `marspot-peer send`
//! to the host's name becomes a `Message` event, and the host reaches a
//! Claude session by that session's name.  No app runs.

mod support;

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use support::Sandbox;

fn peer_bin() -> std::path::PathBuf {
    std::env::current_exe().unwrap().parent().unwrap().parent().unwrap().join("marspot-peer")
}

fn stand_in() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bin/_peerbus_fake_claude.py")
}

#[test]
fn embed_the_host_takes_messages_by_its_name_and_sends_by_a_session_s_name() {
    let sb = Sandbox::new();
    let mut h = sb.host();
    let out = Command::new(peer_bin())
        .args(["send", "--from", "tester", support::HOST, "hello", "there"])
        .env("HOME", sb.dir.join("home"))
        .env_remove("CLAUDE_CONFIG_DIR")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let got = h.wait_line(10, |l| l.starts_with("event Message"));
    assert!(got.contains("text: \"hello there\""), "{got}");
    assert!(got.contains("tester"), "{got}");

    // a Claude session registered under the host's account directory
    let registry = sb.dir.join("home/.claude-profile-1/sessions");
    std::fs::create_dir_all(&registry).unwrap();
    let log = sb.dir.join("peer.log");
    let mut fake = Command::new(stand_in())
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
