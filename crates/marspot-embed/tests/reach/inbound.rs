//! `Inbound::ViaHost` and `Control::ReadOnly` / `None`, end to end.

use super::*;

fn transcripts_hold(sb: &Sandbox, text: &str) -> bool {
    fn walk(dir: &std::path::Path, text: &str) -> bool {
        let Ok(rd) = std::fs::read_dir(dir) else { return false };
        rd.flatten().any(|e| {
            let p = e.path();
            if p.is_dir() { walk(&p, text) } else { std::fs::read_to_string(&p).unwrap_or_default().contains(text) }
        })
    }
    walk(&sb.dir.join("home/.claude-profile-1/projects"), text)
}

/// A message from outside to a session whose inbound goes through the
/// host is kept in the host's inbox naming the session, and nothing
/// of it reaches the agent; the host's own `say`, the host's send by
/// name and a process inside another of its sessions still reach it.
#[test]
fn embed_via_host_a_message_from_outside_reaches_only_the_host() {
    let sb = Sandbox::new();
    let mut h = sb.host();
    let mark = h.mark();
    let w1 = start_with(&mut h, &sb, "w1", "p,via", "");
    let w2 = h.start(&sb, "w2");
    for id in [w1, w2] {
        h.wait_state_from(mark, id, "AwaitingInput", 20);
    }
    send_outside(&sb, "it-host.w1", "outside-secret-1");
    h.wait_line(20, |l| l.starts_with("event Inbox") && l.contains(&format!("to: Some(SessionId({w1}))")));
    let kept = h.cmd("inbox - 10");
    assert!(kept.contains(&format!("|{w1}|")) && kept.contains("tester") && kept.contains("outside-secret-1"), "{kept}");

    assert!(h.cmd(&format!("say {w1} next t1 from-the-host-say")).starts_with("ok say"));
    assert!(log_has(&sb, "from-the-host-say", 20));
    assert!(h.cmd("send it-host.w1 host-send-by-name").starts_with("ok send"));
    assert!(log_has(&sb, "host-send-by-name", 20));
    let divert = sb.state().join(format!("divert/{w1}.sock"));
    assert!(h.cmd(&format!("say {w2} next t2 FAKE-RAW {} inside-word", divert.display())).starts_with("ok say"));
    assert!(log_has(&sb, "inside-word", 20), "from inside the host it passes: {:?}", sb.logged("raw"));

    assert!(!log_has(&sb, "outside-secret-1", 2), "the agent never saw it");
    assert!(!transcripts_hold(&sb, "outside-secret-1"));
    assert!(transcripts_hold(&sb, "from-the-host-say"), "the measure can find what did arrive");
}

/// A read-only session lists helpers and is refused a send and a helper
/// start; a session without control is told control is disabled even
/// when the host's own environment names a socket, and `marspot-peer`
/// in it refuses a helper start and a send without reaching any socket:
/// not the host's, and not the app's it would fall back to.
#[test]
fn embed_a_read_only_session_is_refused_writes_and_one_without_control_has_no_socket() {
    let mut sb = Sandbox::new();
    sb.extra_env.push(("MARSPOT_CONTROL".into(), "/tmp/not-the-host-control.sock".into()));
    let app_dir = sb.dir.join("home/Library/Application Support/marspot");
    std::fs::create_dir_all(&app_dir).unwrap();
    let app = std::os::unix::net::UnixListener::bind(app_dir.join("control.sock")).unwrap();
    app.set_nonblocking(true).unwrap();
    let mut h = sb.host();
    let mark = h.mark();
    let w1 = start_with(&mut h, &sb, "w1", "p,ro", "");
    let w2 = start_with(&mut h, &sb, "w2", "p,noctl", "");
    for id in [w1, w2] {
        h.wait_state_from(mark, id, "AwaitingInput", 20);
    }
    let (pid1, pid2) = (starts(&sb, w1)[0].0.clone(), starts(&sb, w2)[0].0.clone());
    let ro = sb.state().join("control-ro.sock");
    wait_log(&sb, "env", &pid1, 5, |l| l.ends_with(&format!("MARSPOT_CONTROL={}", ro.display())));
    wait_log(&sb, "env", &pid2, 5, |l| l.ends_with("MARSPOT_CONTROL=disabled"));

    assert!(h.cmd(&format!("say {w1} next t1 FAKE-CTL-LIST FAKE-CTL-SEND it-host FAKE-HELPER")).starts_with("ok say"));
    let send = wait_log(&sb, "ctl", &pid1, 20, |l| l.contains("read-only"));
    assert!(send.contains("refuses sending"), "{send}");
    let list = wait_log(&sb, "ctl", &pid1, 20, |l| !l.contains("read-only"));
    assert!(list.contains("\"ok\":true") && list.contains("helpers"), "a read answers: {list}");
    let start = wait_log(&sb, "peer", &pid1, 30, |_| true);
    assert!(!start.contains(&format!("peer\t{pid1}\t0 ")) && start.contains("read-only"), "{start}");
    h.wait_state(w1, "AwaitingInput, tag: Some(\"t1\")", 30);
    assert_eq!(h.cmd("helpers").trim_end(), "ok helpers", "no helper was started");
    assert!(!sb.logged("turn").iter().any(|l| l.contains("from inside")), "nothing was sent");

    assert!(h.cmd(&format!("say {w2} next t2 FAKE-CTL-LIST FAKE-HELPER FAKE-PANE-SEND it-host.w1")).starts_with("ok say"));
    wait_log(&sb, "ctl", &pid2, 20, |l| l.ends_with("control disabled"));
    let start = wait_log(&sb, "peer", &pid2, 30, |_| true);
    assert!(!start.contains(&format!("peer\t{pid2}\t0 ")) && start.contains("control is disabled for this session"), "{start}");
    let send = wait_log(&sb, "pane", &pid2, 30, |_| true);
    assert!(!send.contains(&format!("pane\t{pid2}\t0 ")) && send.contains("control is disabled for this session"), "{send}");
    h.wait_state(w2, "AwaitingInput, tag: Some(\"t2\")", 30);
    assert_eq!(h.cmd("helpers").trim_end(), "ok helpers", "no helper was started through the host's socket");
    assert!(app.accept().is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock), "the app's socket was never reached");
}
