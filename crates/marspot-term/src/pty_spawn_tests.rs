use std::time::{Duration, Instant};

use crate::pty::{Pty, PtyConfig};

// macOS's numbers; nothing in a test process uses the signal
const SIGXFSZ: marspot_sys::c_int = 25;
const ECHILD: i32 = 10;

/// What the shell reports of how it was started: its pid, blocked and
/// ignored signals, whether it leads its session and group, whether the
/// terminal on 0 is its controlling one and it is in the foreground,
/// its directory and its soft limit on open files.
const PROBE: &str = r#"
use POSIX;
my $old = POSIX::SigSet->new; sigprocmask(SIG_BLOCK, POSIX::SigSet->new, $old);
my @blocked = grep { $old->ismember($_) } 1..31;
my @ignored = sort grep { defined $SIG{$_} && $SIG{$_} eq 'IGNORE' } keys %SIG;
my ($stat, $tpgid) = split ' ', `ps -o stat=,tpgid= -p $$`;
my $ctty = open(my $t, '<', '/dev/tty') ? 1 : 0;
print "REPORT pid=$$ blocked=@blocked ignored=@ignored leader=", ($stat =~ /s/ ? 1 : 0),
  " group=", (getpgrp() == $$ ? "own" : "other"), " ctty=$ctty fg=", ($tpgid == $$ ? 1 : 0),
  " cwd=", POSIX::getcwd(), " nofile=", `ulimit -S -n`;
"#;

/// The master's bytes until the shell closes its end, at most 5 s.
fn drain(pty: &mut Pty) -> String {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    while Instant::now() < deadline {
        let mut pfd = marspot_sys::pollfd { fd: pty.raw_master(), events: marspot_sys::POLLIN, revents: 0 };
        // SAFETY: one pollfd on the stack
        if unsafe { marspot_sys::poll(&mut pfd, 1, 100) } <= 0 {
            continue;
        }
        match pty.read(&mut buf) {
            Ok(n) if n > 0 => out.extend_from_slice(&buf[..n]),
            _ => break,
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The shell started through the trampoline is set up as the fork did
/// it: whatever this process ignores or blocks, the shell blocks
/// nothing and has the hangup, interrupt, quit, termination and pipe
/// signals at their defaults; SIGXFSZ, which the fork left alone, stays
/// ignored; it leads a session of its own with the terminal as its
/// controlling one and is in its foreground; it is in the directory
/// asked for, keeps this process's limits, and has the pid the spawn
/// returned (the trampoline execs, it does not start another process),
/// and is in front of the terminal as soon as the spawn returns.
#[test]
fn the_trampolined_shell_is_set_up_as_the_forked_one_was() {
    // SAFETY: signal and limit calls on this test's own process
    unsafe {
        for sig in [marspot_sys::SIGHUP, marspot_sys::SIGINT, SIGXFSZ] {
            marspot_sys::signal(sig, 1);
        }
        let mut set: marspot_sys::sigset_t = std::mem::zeroed();
        marspot_sys::sigemptyset(&mut set);
        marspot_sys::sigaddset(&mut set, marspot_sys::SIGUSR1);
        marspot_sys::sigaddset(&mut set, marspot_sys::SIGTERM);
        marspot_sys::sigprocmask(marspot_sys::SIG_BLOCK, &set, std::ptr::null_mut());
        let mut l = marspot_sys::rlimit { rlim_cur: 0, rlim_max: 0 };
        assert_eq!(marspot_sys::getrlimit(marspot_sys::RLIMIT_NOFILE, &mut l), 0);
        l.rlim_cur = l.rlim_max.min(300);
        assert_eq!(marspot_sys::setrlimit(marspot_sys::RLIMIT_NOFILE, &l), 0);
    }
    let dir = std::fs::canonicalize(std::env::temp_dir()).unwrap();
    let mut pty = Pty::spawn(PtyConfig {
        program: "/usr/bin/perl".into(),
        args: vec!["-e".into(), PROBE.into()],
        cwd: Some(dir.to_string_lossy().into_owned()),
        ..Default::default()
    })
    .expect("spawn the probe");
    let pid = pty.child_pid();
    // the shell has the terminal by the time the spawn returns, as after a fork
    // SAFETY: tcgetpgrp on the master this test owns
    assert_eq!(unsafe { marspot_sys::tcgetpgrp(pty.raw_master()) }, pid, "the shell is in front at once");
    let out = drain(&mut pty);
    let report = out.lines().find_map(|l| l.strip_prefix("REPORT ")).unwrap_or_else(|| panic!("{out:?}"));
    let field = |k: &str| report.split(' ').find_map(|f| f.strip_prefix(&format!("{k}="))).unwrap_or_else(|| panic!("{k} in {report}"));
    assert_eq!(field("pid"), pid.to_string(), "{report}");
    assert!(report.contains("blocked= "), "nothing blocked: {report}");
    let ignored: Vec<&str> = report.split("ignored=").nth(1).unwrap().split(" leader=").next().unwrap().split(' ').collect();
    assert!(ignored.contains(&"XFSZ"), "{report}");
    for sig in ["HUP", "INT", "QUIT", "TERM", "PIPE"] {
        assert!(!ignored.contains(&sig), "{sig} at its default: {report}");
    }
    for (k, v) in [("leader", "1"), ("group", "own"), ("ctty", "1"), ("fg", "1"), ("nofile", "300")] {
        assert_eq!(field(k).trim(), v, "{k}: {report}");
    }
    assert_eq!(field("cwd"), dir.to_string_lossy(), "{report}");
}

/// Every spawn returns with the child's group in front of its terminal,
/// not only one that happened to be slow: forty in a row, each asked at
/// once (forkpty's parent lost this race 37 times in 40).
#[test]
fn every_spawn_returns_with_its_shell_in_front() {
    let mut early = Vec::new();
    for _ in 0..40 {
        let pty = Pty::spawn(PtyConfig { program: "/bin/cat".into(), ..Default::default() }).expect("spawn /bin/cat");
        // SAFETY: tcgetpgrp on the master this test owns
        let fg = unsafe { marspot_sys::tcgetpgrp(pty.raw_master()) };
        if fg != pty.child_pid() {
            early.push(fg);
        }
    }
    assert!(early.is_empty(), "{} of 40 spawns returned with another group in front: {early:?}", early.len());
}

/// An executable script in a directory of its own, as a stand-in for a
/// build at our path that is not a trampoline of this one.
fn stand_in(name: &str, body: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("pty-stand-in-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("marspot-session");
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

/// No child of this test process is left, running or unreaped.
fn no_child_left() -> bool {
    let mut st = 0;
    // SAFETY: a non-blocking wait for any child of this process
    let r = unsafe { marspot_sys::waitpid(-1, &mut st, marspot_sys::WNOHANG) };
    r == -1 && std::io::Error::last_os_error().raw_os_error() == Some(ECHILD)
}

/// What a spawn through `exe` with a 2 s deadline gives, and how long it took.
fn through(exe: &std::path::Path) -> (std::io::Error, Duration) {
    let t = Instant::now();
    let config = PtyConfig { program: "/bin/sh".into(), ..Default::default() };
    let e = super::spawn_through(exe, &config, Duration::from_secs(2)).map(drop).expect_err("not a trampoline of ours");
    (e, t.elapsed())
}

/// A build without the initialiser at our path runs as itself and may
/// hold the pipe as long as it lives: the spawn fails at its deadline,
/// naming the cause, with that process stopped and reaped.  One that
/// lets go of the pipe at once fails at once.
#[test]
fn an_old_build_at_our_path_fails_the_spawn_and_leaves_no_process() {
    let (e, took) = through(&stand_in("holds", "exec /bin/sleep 300"));
    assert_eq!(e.kind(), std::io::ErrorKind::TimedOut, "{e}");
    assert!(e.to_string().contains("did not say it is a trampoline"), "{e}");
    assert!(took >= Duration::from_secs(2) && took < Duration::from_secs(4), "{took:?}");
    assert!(no_child_left(), "the stand-in is reaped");

    let (e, took) = through(&stand_in("serves", "exec 3>&-\nexec /bin/sleep 300"));
    assert_eq!(e.kind(), std::io::ErrorKind::InvalidData, "{e}");
    assert!(took < Duration::from_secs(2), "{took:?}");
    assert!(no_child_left(), "the stand-in is reaped");
}

/// A build that speaks another protocol is no trampoline of this one,
/// whichever side is the older.
#[test]
fn another_protocol_fails_the_spawn_and_leaves_no_process() {
    let (e, took) = through(&stand_in("other", "printf 'marspot-pty-exec 0\\n' >&3\nexec /bin/sleep 300"));
    assert_eq!(e.kind(), std::io::ErrorKind::InvalidData, "{e}");
    assert!(e.to_string().contains("not protocol 1"), "{e}");
    assert!(took < Duration::from_secs(2), "{took:?}");
    assert!(no_child_left(), "the stand-in is reaped");

    // our own initialiser, asked by a spawner of another protocol, says
    // nothing and exits without running the program
    use std::os::fd::AsRawFd;
    let (r, w) = std::io::pipe().unwrap();
    let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
    cmd.args([super::FLAG, "0", "", "/bin/sh", "sh", "-c", "echo ran >&3"]);
    let fds = [(w.as_raw_fd(), 3)];
    let mut child = crate::launch::spawn(&cmd, &crate::launch::Opts { fds: &fds, ..Default::default() }).unwrap();
    drop(w);
    let mut said = Vec::new();
    std::io::Read::read_to_end(&mut { r }, &mut said).unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(126));
    assert!(said.is_empty(), "{:?}", String::from_utf8_lossy(&said));
}
