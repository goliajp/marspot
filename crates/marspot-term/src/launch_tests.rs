use super::*;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;

// macOS's number; nothing in a test process uses it
const SIGXFSZ: sys::c_int = 25;

/// What a process inherited, as it reports it: open descriptors below
/// 64, blocked and ignored signals, whether it leads its session or
/// group, its directory and two variables.
const PROBE: &str = r#"
use POSIX;
my @fds = grep { -e "/dev/fd/$_" } 0..63;
my $old = POSIX::SigSet->new; sigprocmask(SIG_BLOCK, POSIX::SigSet->new, $old);
my @blocked = grep { $old->ismember($_) } 1..31;
my @ignored = sort grep { defined $SIG{$_} && $SIG{$_} eq 'IGNORE' } keys %SIG;
my $stat = `ps -o stat= -p $$`;
my $group = getpgrp() == $$ ? "own" : (getpgrp() == $ARGV[0] ? "parent's" : "other");
print "fds=@fds\nblocked=@blocked\nignored=@ignored\nleader=", ($stat =~ /s/ ? 1 : 0),
  "\ngroup=$group\ncwd=", POSIX::getcwd(), "\nset=", ($ENV{LAUNCH_PROBE_SET} // "-"),
  "\ngone=", ($ENV{LAUNCH_PROBE_GONE} // "-"), "\n";
"#;

struct Setup {
    cmd: Command,
    region: std::fs::File,
    _leaky: std::fs::File,
    out: std::fs::File,
    out_path: std::path::PathBuf,
}

/// A parent holding a descriptor without close-on-exec, a "region" to
/// hand over as fd 4, SIGXFSZ ignored and SIGUSR1 blocked on this thread.
fn setup(name: &str) -> Setup {
    let dir = std::env::temp_dir().join(format!("launch-probe-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let leaky = std::fs::File::open("/dev/null").unwrap();
    let region = std::fs::File::open("/dev/null").unwrap();
    // SAFETY: plain fcntl and signal calls on this test's own process
    unsafe {
        let fd = leaky.as_raw_fd();
        let fl = sys::fcntl(fd, sys::F_GETFD);
        sys::fcntl(fd, sys::F_SETFD, fl & !sys::FD_CLOEXEC);
        sys::signal(SIGXFSZ, 1);
        let mut set: sys::sigset_t = 0;
        sys::sigemptyset(&mut set);
        sys::sigaddset(&mut set, sys::SIGUSR1);
        sys::sigprocmask(sys::SIG_BLOCK, &set, std::ptr::null_mut());
    }
    let out_path = dir.join("out");
    let out = std::fs::File::create(&out_path).unwrap();
    // SAFETY: the parent's process group
    let pgrp = unsafe { sys::getpgrp() };
    let mut cmd = Command::new("/usr/bin/perl");
    cmd.arg("-e").arg(PROBE).arg(pgrp.to_string()).current_dir(&dir);
    cmd.env("LAUNCH_PROBE_SET", "yes").env_remove("LAUNCH_PROBE_GONE");
    // SAFETY: a variable no other code reads; each test runs in a process of its own
    unsafe { std::env::set_var("LAUNCH_PROBE_GONE", "present") };
    Setup { cmd, region, _leaky: leaky, out, out_path }
}

/// The child's report, its directory written as the name it was given.
fn report(s: &Setup) -> String {
    let dir = s.out_path.parent().unwrap();
    let real = std::fs::canonicalize(dir).unwrap();
    let r = std::fs::read_to_string(&s.out_path).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    r.replace(&*real.to_string_lossy(), &dir.file_name().unwrap().to_string_lossy())
}

fn by_launch(name: &str, setsid: bool, pgroup: Option<sys::pid_t>) -> String {
    let s = setup(name);
    let fds = [(s.out.as_raw_fd(), 1), (s.region.as_raw_fd(), 4)];
    let mut child = spawn(&s.cmd, &Opts { fds: &fds, setsid, pgroup, clear_env: false }).unwrap();
    assert!(child.wait().unwrap().success());
    report(&s)
}

/// The same child the way the L3 launcher started it before: a fork, a
/// `pre_exec` moving the region to fd 4 and marking the rest.
fn by_fork(name: &str) -> String {
    let mut s = setup(name);
    let (raw, limit) = (s.region.as_raw_fd(), crate::inherited_fds::close_limit());
    s.cmd.stdout(s.out.try_clone().unwrap());
    // SAFETY: dup2 and fcntl only, between fork and exec; the L3 launcher's hook as it was
    unsafe {
        s.cmd.pre_exec(move || {
            if raw != 4 && sys::dup2(raw, 4) < 0 {
                return Err(io::Error::last_os_error());
            }
            let flags = sys::fcntl(4, sys::F_GETFD);
            if flags >= 0 {
                sys::fcntl(4, sys::F_SETFD, flags & !sys::FD_CLOEXEC);
            }
            crate::inherited_fds::close_inherited(limit, &[4]);
            Ok(())
        });
    }
    assert!(s.cmd.status().unwrap().success());
    report(&s)
}

#[test]
fn a_launched_child_inherits_what_a_forked_one_did() {
    let old = by_fork("fork");
    let new = by_launch("launch", false, None);
    // whatever this process inherited from the runner, both children agree
    assert_eq!(old.replace("-fork", "-launch"), new, "the forked child, then the launched one");
    // and what this test set is as it set it: SIGXFSZ stays ignored,
    // SIGPIPE (which the Rust runtime ignores here) is back to its default,
    // SIGUSR1 (30) blocked on this thread stays blocked
    let ignored: Vec<&str> = new.lines().find_map(|l| l.strip_prefix("ignored=")).unwrap_or_default().split(' ').collect();
    assert!(ignored.contains(&"XFSZ") && !ignored.contains(&"PIPE"), "{new}");
    let pid = std::process::id();
    let rest: String = new.lines().filter(|l| !l.starts_with("ignored=")).map(|l| format!("{l}\n")).collect();
    let expected = format!("fds=0 1 2 4\nblocked=30\nleader=0\ngroup=parent's\ncwd=launch-probe-{pid}-launch\nset=yes\ngone=-\n");
    assert_eq!(rest, expected);
}

#[test]
fn a_child_can_lead_a_session_or_a_group_of_its_own() {
    let r = by_launch("setsid", true, None);
    assert!(r.contains("leader=1\ngroup=own\n"), "{r}");
    let r = by_launch("pgroup", false, Some(0));
    assert!(r.contains("leader=0\ngroup=own\n"), "{r}");
}

#[test]
fn a_child_that_exits_is_reaped_once_and_one_running_is_killed() {
    let mut c = spawn(Command::new("/bin/sh").args(["-c", "exit 3"]), &Opts::default()).unwrap();
    assert_eq!(c.wait().unwrap().code(), Some(3));
    assert_eq!(c.try_wait().unwrap().and_then(|s| s.code()), Some(3));
    assert!(c.kill().is_ok(), "a reaped child is not signalled");

    let mut c = spawn(Command::new("/bin/sleep").arg("30"), &Opts::default()).unwrap();
    assert!(c.try_wait().unwrap().is_none());
    c.kill().unwrap();
    assert_eq!(c.wait().unwrap().signal(), Some(sys::SIGKILL));
}

#[test]
fn a_cleared_environment_holds_only_what_the_command_sets() {
    let mut cmd = Command::new("/usr/bin/env");
    cmd.env_clear().env("ONLY", "this");
    let (r, w) = std::io::pipe().unwrap();
    let opts = Opts { fds: &[(w.as_raw_fd(), 1)], clear_env: true, ..Default::default() };
    let mut c = spawn(&cmd, &opts).unwrap();
    drop(w);
    let mut out = String::new();
    io::Read::read_to_string(&mut { r }, &mut out).unwrap();
    assert!(c.wait().unwrap().success());
    assert_eq!(out, "ONLY=this\n");
}

#[test]
fn a_program_that_cannot_start_is_an_error_and_a_bare_name_is_refused() {
    assert!(spawn(&Command::new("/nonexistent/marspot-session"), &Opts::default()).is_err());
    let e = spawn(&Command::new("sh"), &Opts::default()).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
}
