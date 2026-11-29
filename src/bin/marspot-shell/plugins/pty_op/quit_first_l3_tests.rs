//! A terminate step with a quit, against real session processes and a
//! stand-in at the shell's prompt: one that ends on the keys, one that
//! ignores them and dies on the signal, one that ignores both and is
//! killed; and the keys left out for a terminal that would turn them
//! into SIGINT, or a program said to be busy.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::terminate::BusyFn;
use super::{front, OpEnv, OpOutcome, OpRunner, PtyIo, PtyOp, RealEnv, Step};
use crate::plugins::l3_support_tests::{spawn_l3, until, Proxy, Root};
use crate::plugins::{EndReason, LogLevel, PaneSession, PaneSessionHost};
use marspot_term::test_env::EnvGuard;

/// The terminal raw, as a full-screen program keeps it, so Ctrl-C is a
/// byte it reads and not a signal.  `quits` ends on two of them;
/// `stubborn` ignores them; `deaf` ignores them and SIGTERM too.
/// `cooked` keeps ISIG on, so a Ctrl-C reaches it as SIGINT, and exits
/// 7 on one.
const STANDIN: &str = r#"#!/usr/bin/perl
my $mode = shift;
my $saved = `stty -g`;
chomp $saved;
system($mode eq 'cooked' ? "stty -icanon -echo" : "stty raw -echo");
$SIG{TERM} = 'IGNORE' if $mode eq 'deaf';
$SIG{INT} = sub { system("stty $saved"); exit 7 } if $mode eq 'cooked';
$| = 1;
print "STANDIN-READY\r\n";
my $n = 0;
while (sysread(STDIN, my $b, 64)) {
    $n += () = $b =~ /\x03/g;
    if ($mode eq 'quits' && $n >= 2) {
        system("stty $saved");
        exit 0;
    }
}
"#;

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

/// The stand-in in `mode` taken down by a quit-first terminate; its
/// `ended` line and the run's outcome.
fn take_down(mode: &str, n: u64, wait: Duration, busy: Option<BusyFn>) -> Option<(String, Option<OpOutcome>)> {
    if std::env::var_os("MARSPOT_PTY_INTEGRATION").is_none() {
        eprintln!("SKIPPED: needs real session processes — set MARSPOT_PTY_INTEGRATION=1 (bin/test.sh does)");
        return None;
    }
    let root = Root(PathBuf::from(format!("/tmp/msqf-{}-{n}", std::process::id())));
    let _ = fs::remove_dir_all(&root.0);
    let state = root.0.join("state");
    fs::create_dir_all(&state).unwrap();
    let mut vars = EnvGuard::new();
    vars.set("MARSPOT_STATE_DIR", &state);
    let script = root.0.join("standin");
    fs::write(&script, STANDIN).unwrap();
    fs::set_permissions(&script, <fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755)).unwrap();
    let shell = marspot_term::test_env::shell_without_rc_files(&root.0, "/bin/zsh");
    let sid = u64::from(std::process::id()) * 100_000 + 40 + n;
    let l3 = spawn_l3(sid, &shell, "/usr/bin:/bin", &[]);
    let obs = || crate::observe::shared().fresh(crate::observe::NOW);
    let shell_pid = until("the shell", || obs().session(sid).and_then(|s| s.shell)).pid;
    let io: Arc<dyn PtyIo> = Arc::new(Proxy::of(&l3));
    io.send(sid, format!("{} {mode}\r", script.display()).as_bytes()).unwrap();
    let env = RealEnv::new(Arc::clone(&io));
    until("the stand-in to have set its terminal", || {
        let tail = env.output_tail(sid, 64 * 1024);
        tail.windows(13).any(|w| w == b"STANDIN-READY").then_some(())
    });
    let target = until("the stand-in in front", || front::program_in_front(shell_pid, |_| true));

    let step = Step::terminate(target, libc::SIGTERM)
        .escalate_after(Duration::from_millis(500), libc::SIGKILL)
        .quit_first(shell_pid, b"\x03\x03".to_vec(), wait);
    let op = PtyOp::new("test.quit").step(match busy {
        Some(b) => step.quit_unless_busy(b),
        None => step,
    });
    let out = Arc::new(Mutex::new(None));
    let sink = Arc::clone(&out);
    let mut run = OpRunner::new(op, Box::new(env)).on_finish(move |_, o| *sink.lock().unwrap() = Some(o.clone()));
    let host = Pane { sid, ended: Mutex::new(false), lines: Mutex::default() };
    let deadline = Instant::now() + Duration::from_secs(20);
    while !*host.ended.lock().unwrap() && Instant::now() < deadline {
        run.on_tick(&host);
        std::thread::sleep(Duration::from_millis(16));
    }
    run.on_end(&host, EndReason::PluginRequested);
    let lines = host.lines.lock().unwrap().clone();
    let ended = lines.iter().find(|l| l.starts_with("test.quit.ended")).cloned().unwrap_or_else(|| panic!("{lines:#?}"));
    until("the shell back in front", || matches!(front::of(shell_pid), front::Front::Shell).then_some(()));
    drop(l3);
    let outcome = out.lock().unwrap().clone();
    Some((ended, outcome))
}

/// The number after `field=` in `line`.
fn ms(line: &str, field: &str) -> u64 {
    let at = line.find(field).unwrap_or_else(|| panic!("{field} in {line}")) + field.len();
    line[at..].split(' ').next().unwrap().parse().unwrap()
}

#[test]
fn a_program_that_ends_on_the_keys_is_not_signalled() {
    // a long wait: on a loaded runner the stand-in may take a while to
    // read the keys, and the signal must not win the race
    let Some((ended, outcome)) = take_down("quits", 1, Duration::from_secs(3), None) else { return };
    assert_eq!(outcome, Some(OpOutcome::Done));
    assert!(ended.contains("path=quit keys=sent exit=0"), "{ended}");
    assert!(ms(&ended, "after_ms=") < 3000, "inside the wait: {ended}");
}

#[test]
fn a_program_that_ignores_the_keys_gets_the_signal_after_the_wait() {
    let Some((ended, outcome)) = take_down("stubborn", 2, Duration::from_millis(400), None) else { return };
    assert_eq!(outcome, Some(OpOutcome::Done));
    assert!(ended.contains("path=signal keys=sent signal=sigterm exit=signal:15"), "{ended}");
    assert!(ms(&ended, "after_ms=") >= 400, "not before the wait was out: {ended}");
}

#[test]
fn a_program_that_ignores_the_keys_and_the_signal_is_killed() {
    let Some((ended, outcome)) = take_down("deaf", 3, Duration::from_millis(400), None) else { return };
    assert_eq!(outcome, Some(OpOutcome::Done));
    assert!(ended.contains("path=signal keys=sent signal=sigkill exit=signal:9"), "{ended}");
    assert!(ms(&ended, "after_ms=") >= 900, "the escalation counts from the signal: {ended}");
}

#[test]
fn a_terminal_that_turns_the_keys_into_sigint_gets_the_signal_instead() {
    // typed, the keys would be a SIGINT the stand-in exits 7 on
    let Some((ended, outcome)) = take_down("cooked", 4, Duration::from_secs(3), None) else { return };
    assert_eq!(outcome, Some(OpOutcome::Done));
    assert!(ended.contains("path=signal keys=skipped reason=isig signal=sigterm exit=signal:15"), "{ended}");
    assert!(ms(&ended, "after_ms=") < 3000, "without the wait: {ended}");
}

#[test]
fn a_busy_program_gets_the_signal_without_the_keys() {
    // typed, the keys would end it with exit 0
    let busy: BusyFn = |_, _| true;
    let Some((ended, outcome)) = take_down("quits", 5, Duration::from_secs(3), Some(busy)) else { return };
    assert_eq!(outcome, Some(OpOutcome::Done));
    assert!(ended.contains("path=signal keys=skipped reason=busy signal=sigterm exit=signal:15"), "{ended}");
    assert!(ms(&ended, "after_ms=") < 3000, "without the wait: {ended}");
}

#[test]
fn a_program_not_busy_is_still_asked_to_quit() {
    let idle: BusyFn = |_, _| false;
    let Some((ended, outcome)) = take_down("quits", 6, Duration::from_secs(3), Some(idle)) else { return };
    assert_eq!(outcome, Some(OpOutcome::Done));
    assert!(ended.contains("path=quit keys=sent exit=0"), "{ended}");
}
