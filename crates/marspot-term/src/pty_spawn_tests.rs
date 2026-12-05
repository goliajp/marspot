use std::time::{Duration, Instant};

use crate::pty::{Pty, PtyConfig};

// macOS's number; nothing in a test process uses it
const SIGXFSZ: marspot_sys::c_int = 25;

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
