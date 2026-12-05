//! Hosted sessions end to end: a host process, real session processes
//! and the stand-in agent, with no app anywhere.

mod support;

use support::{Sandbox, alive, kill9_gone};

/// Acceptance 1: no app; a resident session, three messages, three
/// turns that end, each state change carrying its message's tag; then
/// the session ends and its process with it.
#[test]
fn embed_three_messages_make_three_turns_without_the_app() {
    let sb = Sandbox::new();
    let mut h = sb.host();
    let id = h.start(&sb, "w1");
    h.wait_state(id, "AwaitingInput", 20);
    for n in 1..=3 {
        let a = h.cmd(&format!("say {id} next t{n} message {n}"));
        assert!(a.starts_with("ok say"), "{a}");
        h.wait_line(20, |l| l.contains(&format!("state: Busy, tag: Some(\"t{n}\")")));
        h.wait_line(20, |l| l.contains(&format!("state: AwaitingInput, tag: Some(\"t{n}\")")));
    }
    let big = h.cmd(&format!("say {id} next - {}", "x".repeat(256 * 1024 + 1)));
    assert!(big.starts_with("err say") && big.contains("MessageBytes is at its limit of 262144"), "{}", &big[..big.len().min(200)]);
    let turns = sb.logged("turn");
    assert_eq!(turns.len(), 3, "{turns:?}");
    assert!(turns[2].ends_with("\tmessage 3"), "{turns:?}");
    let listed = h.cmd("sessions");
    assert!(listed.contains(&format!("{id}:w1:AwaitingInput:")), "{listed}");

    let pid = sb.l3_pid(id);
    assert!(h.cmd(&format!("end {id}")).starts_with("ok end"));
    h.wait_state(id, "Gone", 10);
    assert!(!alive(pid), "the session process ended with the session");
    assert!(h.cmd("sessions").trim_end() == "ok sessions", "no session is left");
}

/// Acceptance 2: the host is killed while a turn runs; a new host
/// attaches to the same process under the same number, and the turn
/// finishes there, its agent never started again.
#[test]
fn embed_a_host_killed_mid_turn_attaches_to_the_same_session() {
    let sb = Sandbox::new();
    let mut h = sb.host();
    let id = h.start(&sb, "w1");
    h.wait_state(id, "AwaitingInput", 20);
    let pid = sb.l3_pid(id);
    std::fs::write(sb.hold(), "").unwrap();
    h.cmd(&format!("say {id} next t1 the long one"));
    h.wait_state(id, "Busy", 20);
    h.kill9();
    assert!(h.output_ends_within(5), "the session process holds none of the host's output open");
    assert!(alive(pid), "the session process outlived its host");

    let mut h = sb.host();
    h.wait_line(10, |l| l.contains(&format!("SessionRestored {{ s: SessionId({id}), how: Reattached }}")));
    assert_eq!(sb.l3_pid(id), pid, "the same session process");
    std::fs::remove_file(sb.hold()).unwrap();
    h.wait_state(id, "AwaitingInput", 20);
    assert_eq!(sb.logged("start").len(), 1, "the agent was not started again");
    let config = sb.dir.join("home/.claude-profile-1/projects");
    let transcript = walk(&config).into_iter().find(|p| p.extension().is_some_and(|e| e == "jsonl")).unwrap();
    assert!(std::fs::read_to_string(transcript).unwrap().contains("reply: the long one"), "the turn's output is whole");
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() { out.extend(walk(&p)) } else { out.push(p) }
    }
    out
}

/// Acceptance 3: every session process is gone, as after a machine
/// restart; the next host starts each resident session again under its
/// number, and its agent resumes the conversation it was started with.
#[test]
fn embed_lost_session_processes_come_back_resumed() {
    let sb = Sandbox::new();
    let mut h = sb.host();
    let mark = h.mark();
    let ids = [h.start(&sb, "w1"), h.start(&sb, "w2")];
    for id in ids {
        h.wait_state_from(mark, id, "AwaitingInput", 20);
    }
    let convs: Vec<String> = sb.logged("start").iter().map(|l| l.split(' ').nth(1).unwrap().to_string()).collect();
    h.kill9();
    let agents: Vec<i32> = sb.logged("start").iter().map(|l| l.split('\t').nth(1).unwrap().parse().unwrap()).collect();
    for id in ids {
        kill9_gone(sb.l3_pid(id));
    }
    for pid in agents {
        kill9_gone(pid);
    }

    let mut h = sb.host();
    let mark = h.mark();
    for id in ids {
        h.wait_from(mark, 30, |l| l.contains(&format!("SessionRestored {{ s: SessionId({id}), how: Resumed }}")));
        let idle = format!("SessionState {{ s: SessionId({id}), state: AwaitingInput");
        h.wait_from(mark, 20, |l| l.contains(&idle));
    }
    let resumed: Vec<String> = sb.logged("start").into_iter().skip(2).collect();
    assert_eq!(resumed.len(), 2, "{resumed:?}");
    for conv in &convs {
        assert!(resumed.iter().any(|l| l.contains(&format!("--resume {conv}"))), "{conv} resumed: {resumed:?}");
    }
    assert!(h.cmd(&format!("say {} next t9 after", ids[0])).starts_with("ok say"));
    h.wait_line(20, |l| l.contains("state: AwaitingInput, tag: Some(\"t9\")"));
}

/// Acceptance 8, the parts that do not need a cap: a permission flag
/// is refused by name, and with no cap written a bypass session is
/// refused, all before anything starts.  One root, one host.
#[test]
fn embed_refuses_permission_flags_a_class_above_the_cap_and_a_second_host() {
    let sb = Sandbox::new();
    let mut h = sb.host();
    let work = sb.work();
    for flag in ["--permission-mode", "--dangerously-skip-permissions"] {
        let a = h.cmd(&format!("start w1 {} 1 1 p {flag} x", work.display()));
        assert!(a.starts_with("err start") && a.contains(flag), "{a}");
    }
    let a = h.cmd(&format!("start w1 {} 1 1 b", work.display()));
    assert!(a.starts_with("err start") && a.contains("Bypass is above Prompting"), "{a}");
    assert!(sb.logged("start").is_empty(), "no agent was started");

    let out = std::process::Command::new(support::host_bin())
        .args([support::HOST, sb.state().to_str().unwrap(), support::session_bin().to_str().unwrap()])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains(&format!("is open in process {}", h.pid())), "{text}");
}
