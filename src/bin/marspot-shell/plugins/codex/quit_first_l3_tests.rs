//! A refresh against a real session process and the codex stand-in:
//! codex is ended by its own quit keys, exits 0, and its unsent draft
//! comes back in the codex that resumes the thread.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::pane::{refresh_op, PaneCodex};
use super::standin_support_tests::{build_standin, codex_in, shell_of, Daemon, write_rollout};
use crate::plugins::l3_support_tests::{spawn_l3, Proxy, Root};
use crate::plugins::pty_op::{OpOutcome, OpRunner, PtyIo, RealEnv};
use crate::plugins::{EndReason, LogLevel, PaneSession, PaneSessionHost};
use marspot_term::test_env::EnvGuard;

/// The pane the run is on, recording what it logs.
struct Pane {
    sid: u64,
    ended: Mutex<bool>,
    lines: Mutex<Vec<String>>,
}

impl PaneSessionHost for Pane {
    fn shelld_session_id(&self) -> u64 {
        self.sid
    }
    fn end(&self) {
        *self.ended.lock().unwrap() = true;
    }
    fn set_badge(&self, _: &str) {}
    fn log(&self, _: LogLevel, tag: &str, msg: &str) {
        self.lines.lock().unwrap().push(format!("{tag} {msg}"));
    }
}

/// How long a wait goes on before it is taken for a hang. Only a guard:
/// the python stand-in can take tens of seconds to start on a runner
/// that gives the test a sliver of a core.
const LIMIT: Duration = Duration::from_secs(90);

/// `f`'s first Some, asked every 100 ms.
fn waited<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    eprintln!("waiting for {what}");
    let deadline = Instant::now() + LIMIT;
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Wait for the draft in pane `sid`'s input box, saying what the box
/// and the screen held if it does not come.
fn draft_shown(sid: u64, what: &str) {
    let deadline = Instant::now() + LIMIT;
    loop {
        let got = marspot::pane_read::composer(sid).ok().flatten();
        if got.as_deref() == Some("half a sentence") {
            return;
        }
        assert!(Instant::now() < deadline, "{what}: the box held {got:?}; the screen:\n{}", marspot::pane_read::screen(sid, 0).unwrap_or_default());
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn a_refresh_ends_codex_with_its_own_quit_and_carries_the_draft() {
    refresh_carrying_the_draft(false, "path=quit keys=sent exit=0");
}

#[test]
fn a_refresh_mid_turn_signals_codex_without_the_keys_and_carries_the_draft() {
    // the stand-in exits 143 on SIGTERM, and 0 on the keys
    refresh_carrying_the_draft(true, "path=signal keys=skipped reason=busy signal=sigterm exit=143");
}

/// A refresh of a stand-in holding a draft, with peerbus saying a turn
/// runs or not; its `ended` line must hold `want`.
fn refresh_carrying_the_draft(turn_running: bool, want: &str) {
    if std::env::var_os("MARSPOT_PTY_INTEGRATION").is_none() {
        eprintln!("SKIPPED: needs real session processes — set MARSPOT_PTY_INTEGRATION=1 (bin/test.sh does)");
        return;
    }
    let root = Root(PathBuf::from(format!("/tmp/mscq-{}-{}", std::process::id(), u8::from(turn_running))));
    let _ = fs::remove_dir_all(&root.0);
    let (bin, home, state, work) = (root.0.join("bin"), root.0.join("home"), root.0.join("state"), root.0.join("work"));
    let account = home.join(".codex-profile-1");
    for d in [&bin, &account, &state, &work] {
        fs::create_dir_all(d).unwrap();
    }
    let _daemon = Daemon::of(&account, &root.0);
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", &state).set("HOME", &home);
    build_standin(&bin.join("codex"));
    let thread = "01a133f4-8e7b-7331-9630-9c40ff4b4680";
    write_rollout(&account, thread, &work);
    write_long_turn(&account, thread);
    let shell = marspot_term::test_env::shell_without_rc_files(&root.0, "/bin/zsh");
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let sid = u64::from(std::process::id()) * 100_000 + 7 + u64::from(turn_running);
    let l3 = spawn_l3(sid, &shell, &path, &[]);
    let shell_pid = waited("the shell", || shell_of(sid));
    let io: Arc<dyn PtyIo> = Arc::new(Proxy::of(&l3));
    let line = format!("cd '{}' && CODEX_HOME='{}' codex resume {thread}\r", work.display(), account.display());
    io.send(sid, line.as_bytes()).unwrap();
    let old = waited("the stand-in in front", || codex_in(sid));
    waited("its input box", || marspot::pane_read::screen(sid, 0).ok().filter(|s| s.contains("Ask Codex to do anything")));
    io.send(sid, b"half a sentence").unwrap();
    draft_shown(sid, "the draft in its input box");

    let view = crate::plugins::peerbus::ThreadView { codex: old, home: account.clone(), thread: thread.into(), idle: !turn_running, turn_running, ends: Default::default(), resume_unconfirmed_until: None };
    crate::plugins::peerbus::publish_threads([(sid, view)].into_iter().collect());
    let pane = PaneCodex { sid: 0, codex: old, shell_pid: shell_pid.pid, profile: Some(1), argv: None };
    let release = super::update::Release::parse("0.172.0").unwrap();
    let op = refresh_op(&pane, &account, thread, Some(work.display().to_string()), release).expect("op builds");
    let out = Arc::new(Mutex::new(None));
    let sink = Arc::clone(&out);
    let mut run = OpRunner::new(op, Box::new(RealEnv::new(Arc::clone(&io))))
        .on_finish(move |_, o| *sink.lock().unwrap() = Some(o.clone()));
    let host = Pane { sid, ended: Mutex::new(false), lines: Mutex::default() };
    let deadline = Instant::now() + 2 * LIMIT;
    while !*host.ended.lock().unwrap() && Instant::now() < deadline {
        run.on_tick(&host);
        std::thread::sleep(Duration::from_millis(16));
    }
    run.on_end(&host, EndReason::PluginRequested);
    let lines = host.lines.lock().unwrap().clone();
    let ended = lines.iter().find(|l| l.starts_with("codex.refresh.ended")).unwrap_or_else(|| panic!("{lines:#?}"));
    assert!(ended.contains(want), "{want}: {ended}");
    // taken by the product's own floor and quiet, not by running out
    let frame = lines.iter().find(|l| l.starts_with("codex.refresh.quiet ") && l.contains("step=first_frame"));
    assert!(frame.is_some(), "no first_frame quiet line: the stand-in's first frame may be under the 2048-byte floor, lengthen write_long_turn\n{lines:#?}");
    assert_eq!(out.lock().unwrap().clone(), Some(OpOutcome::Done), "{lines:#?}");

    let new = waited("the resumed stand-in", || codex_in(sid).filter(|c| *c != old));
    draft_shown(sid, "the draft back in its input box");
    unsafe { libc::kill(new.pid, libc::SIGTERM) };
    waited("the resumed stand-in to be gone", || codex_in(sid).is_none().then_some(()));
    drop(l3);
}

/// A turn with a long message on the thread, so the stand-in redraws a
/// transcript on resume as codex does: its first frame then clears the
/// floor a real codex frame clears, while the line's echo and the
/// stand-in's startup bytes stay well under it. Measured at 80x24:
/// 2227 B from the line to the end of the first frame.
fn write_long_turn(home: &std::path::Path, thread: &str) {
    let path = home.join(format!("sessions/2026/11/28/rollout-2026-11-28T00-00-00-{thread}.jsonl"));
    let text = "the quick brown fox jumps over the lazy dog ".repeat(30);
    let started = r#"{"timestamp":"2026-11-28T00:00:01.000Z","type":"event_msg","payload":{"type":"task_started","turn_id":"t1"}}"#;
    let user = format!(
        r#"{{"timestamp":"2026-11-28T00:00:01.000Z","type":"response_item","payload":{{"type":"message","role":"user","content":[{{"type":"input_text","text":"{}"}}]}}}}"#,
        text.trim_end()
    );
    let mut f = fs::OpenOptions::new().append(true).open(path).unwrap();
    std::io::Write::write_all(&mut f, format!("{started}\n{user}\n").as_bytes()).unwrap();
}
