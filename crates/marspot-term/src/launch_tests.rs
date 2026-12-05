use super::*;
use std::os::fd::AsRawFd;
use std::os::unix::process::{CommandExt, ExitStatusExt};

// macOS's number; nothing in a test process uses it
const SIGXFSZ: sys::c_int = 25;

/// What a process inherited, as it reports it: open descriptors below
/// 64, blocked and ignored signals, whether it leads its session or
/// group, its directory, two variables and its soft limits on open
/// files and file size (in bytes, independent of shell block size).
const PROBE: &str = r#"
use POSIX;
my @fds = grep { is_open($_) } 0..63;
my $old = POSIX::SigSet->new; sigprocmask(SIG_BLOCK, POSIX::SigSet->new, $old);
my @blocked = grep { $old->ismember($_) } 1..31;
my @ignored = sort grep { defined $SIG{$_} && $SIG{$_} eq 'IGNORE' } keys %SIG;
my $stat = `ps -o stat= -p $$`;
my $limits = qx{python3 -c 'import resource as r; print(r.getrlimit(r.RLIMIT_NOFILE)[0], r.getrlimit(r.RLIMIT_FSIZE)[0])'};
chomp $limits;
my $group = getpgrp() == $$ ? "own" : (getpgrp() == $ARGV[0] ? "parent's" : "other");
print "fds=@fds\nblocked=@blocked\nignored=@ignored\nleader=", ($stat =~ /s/ ? 1 : 0),
  "\ngroup=$group\ncwd=", POSIX::getcwd(), "\nset=", ($ENV{LAUNCH_PROBE_SET} // "-"),
  "\ngone=", ($ENV{LAUNCH_PROBE_GONE} // "-"), "\nlimits=", $limits, "\n";
"#;

struct Setup {
    cmd: Command,
    region: std::fs::File,
    _leaky: std::fs::File,
    out: std::fs::File,
    out_path: std::path::PathBuf,
}

/// A parent holding a descriptor without close-on-exec, a "region" to
/// hand over as fd 4, SIGXFSZ ignored, SIGTERM and SIGUSR1 blocked on
/// this thread (a session process blocks SIGTERM around its own exec),
/// and soft limits no runner sets: 300 open files, files up to 1 GiB.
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
        let mut set: sys::sigset_t = std::mem::zeroed();
        sys::sigemptyset(&mut set);
        sys::sigaddset(&mut set, sys::SIGUSR1);
        sys::sigaddset(&mut set, sys::SIGTERM);
        sys::sigprocmask(sys::SIG_BLOCK, &set, std::ptr::null_mut());
        for (res, soft) in [(sys::RLIMIT_NOFILE, 300), (sys::RLIMIT_FSIZE, 1 << 30)] {
            let mut l = sys::rlimit { rlim_cur: 0, rlim_max: 0 };
            assert_eq!(sys::getrlimit(res, &mut l), 0);
            l.rlim_cur = soft.min(l.rlim_max);
            assert_eq!(sys::setrlimit(res, &l), 0);
        }
    }
    let out_path = dir.join("out");
    let out = std::fs::File::create(&out_path).unwrap();
    // SAFETY: the parent's process group
    let pgrp = unsafe { sys::getpgrp() };
    let mut cmd = Command::new("/usr/bin/perl");
    cmd.arg("-e").arg(format!("{}{PROBE}", crate::fd_window::IS_OPEN_PL)).arg(pgrp.to_string()).current_dir(&dir);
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
    let mut child = spawn(&s.cmd, &Opts { fds: &fds, setsid, pgroup, ..Default::default() }).unwrap();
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
fn a_launched_child_inherits_what_a_forked_one_did_but_a_blocked_signal() {
    // a probe in another test process looks up the same numbers meanwhile
    let _peer = Peer::start();
    let old = by_fork("fork");
    let new = by_launch("launch", false, None);
    // the one difference on purpose: the fork, std's included, passed on
    // the calling thread's mask (SIGTERM and SIGUSR1); the launch
    // blocks nothing
    let blocked = |r: &str| r.lines().find_map(|l| l.strip_prefix("blocked=")).map(str::to_string);
    let (a, b) = (sys::SIGTERM.min(sys::SIGUSR1), sys::SIGTERM.max(sys::SIGUSR1));
    assert_eq!(blocked(&old), Some(format!("{a} {b}")), "{old}");
    assert_eq!(blocked(&new).as_deref(), Some(""), "{new}");
    // otherwise, whatever this process inherited from the runner, both children agree
    let unmasked = |r: &str| r.lines().filter(|l| !l.starts_with("blocked=")).map(|l| format!("{l}\n")).collect::<String>();
    assert_eq!(unmasked(&old).replace("-fork", "-launch"), unmasked(&new), "the forked child, then the launched one");
    // and what this test set is as it set it: SIGXFSZ stays ignored,
    // SIGPIPE (which the Rust runtime ignores here) is back to its default
    let ignored: Vec<&str> = new.lines().find_map(|l| l.strip_prefix("ignored=")).unwrap_or_default().split(' ').collect();
    assert!(ignored.contains(&"XFSZ") && !ignored.contains(&"PIPE"), "{new}");
    let pid = std::process::id();
    let rest: String = new.lines().filter(|l| !l.starts_with("ignored=")).map(|l| format!("{l}\n")).collect();
    let expected = format!("fds=0 1 2 4\nblocked=\nleader=0\ngroup=parent's\ncwd=launch-probe-{pid}-launch\nset=yes\ngone=-\nlimits=300 1073741824\n");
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
fn a_program_that_cannot_start_is_an_error_and_a_bare_name_is_found_on_path() {
    assert!(spawn(&Command::new("/nonexistent/marspot-session"), &Opts::default()).is_err());
    let e = spawn(&Command::new("marspot-no-such-program"), &Opts::default()).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::NotFound);
    // the child's PATH, not this process's, as Command searches it
    let mut sh = Command::new("printf");
    sh.arg("found").env("PATH", "/nonexistent:/usr/bin");
    let out = output(&sh).unwrap();
    assert_eq!(out.stdout, b"found");
    sh.env("PATH", "/nonexistent");
    assert_eq!(output(&sh).unwrap_err().kind(), io::ErrorKind::NotFound);
}

#[test]
fn output_captures_both_streams_and_status_inherits() {
    // more than a pipe holds on each stream, so reading one after the other would stall
    let both = "head -c 200000 /dev/zero; head -c 200000 /dev/zero >&2; printf x";
    let out = output(Command::new("/bin/sh").args(["-c", both])).unwrap();
    assert_eq!((out.stdout.len(), out.stderr.len()), (200_001, 200_000));
    assert!(out.status.success());
    let quiet = output_quiet(Command::new("/bin/sh").args(["-c", "printf out; printf err >&2"])).unwrap();
    assert_eq!((quiet.stdout.as_slice(), quiet.stderr.as_slice()), (&b"out"[..], &b""[..]));
    assert!(status(&Command::new("/usr/bin/true")).unwrap().success());
    assert!(!status(&Command::new("/usr/bin/false")).unwrap().success());
}

#[test]
fn a_piped_stdin_is_written_and_closed_by_wait() {
    let opts = Opts::stdio(Io::Piped, Io::Piped, Io::Null);
    let mut child = spawn(&Command::new("/bin/cat"), &opts).unwrap();
    io::Write::write_all(child.stdin.as_mut().unwrap(), b"through").unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.stdout, b"through");
    let both = Opts { stdin: Io::Null, fds: &[(1, 0)], ..Default::default() };
    assert_eq!(spawn(&Command::new("/bin/cat"), &both).unwrap_err().kind(), io::ErrorKind::InvalidInput);
}

/// A pipe made the two steps std's sockets and pipes take on macOS
/// (`pipe`, then `FD_CLOEXEC`), with `between` in the middle.
fn pipe_in_two_steps(between: &mut dyn FnMut(RawFd)) {
    let mut fds = [0; 2];
    assert_eq!(unsafe { sys::pipe(fds.as_mut_ptr()) }, 0);
    between(fds[1]);
    for fd in fds {
        unsafe {
            sys::fcntl(fd, sys::F_SETFD, sys::FD_CLOEXEC);
            sys::close(fd);
        }
    }
}

#[test]
fn a_child_started_inside_a_creation_window_takes_nothing() {
    use crate::fd_window::{Seen, child_inside_window};
    // plain: the window is real and std's own child lands in it
    assert_eq!(child_inside_window(pipe_in_two_steps), Seen { plain: true, launched: false });
}

/// Another process looking up `/dev/fd/0` to `/dev/fd/2` over and over,
/// as a probe in a test running beside this one does: each lookup resets
/// the type of the node devfs shares between processes for that number.
/// Ended and reaped when dropped, and gone by itself after 30 s.
struct Peer(std::process::Child);

impl Peer {
    fn start() -> Peer {
        let look = "my $end = time + 30; while (time < $end) { for (0..2) { open(my $h, '<', \"/dev/fd/$_\") and close $h } }";
        let null = std::process::Stdio::null;
        Peer(Command::new("/usr/bin/perl").args(["-e", look]).stdin(null()).stdout(null()).stderr(null()).spawn().unwrap())
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn the_open_check_never_reads_an_open_descriptor_as_closed_while_another_process_looks_it_up() {
    let _peer = Peer::start();
    let count = "my $miss = 0; for (1..100000) { is_open($_) or $miss++ for 0..2 } print $miss";
    let out = Command::new("/usr/bin/perl").arg("-e").arg(format!("{}{count}", crate::fd_window::IS_OPEN_PL)).stdin(std::process::Stdio::null()).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "0", "{}", String::from_utf8_lossy(&out.stderr));
}

/// Spawn-and-reap time of `/usr/bin/true` from a process with 1 GiB
/// resident: the launcher, std's `Command` with a `pre_exec` (a fork,
/// the old path) and plain `Command`.  Prints medians and p95 in µs;
/// asserts nothing.  `--run-ignored only` to run it.
#[test]
#[ignore]
fn spawn_latency_from_a_large_process() {
    let mut big = vec![0u8; 1 << 30];
    for i in (0..big.len()).step_by(4096) {
        big[i] = 1;
    }
    let time = |f: &mut dyn FnMut()| {
        let mut us: Vec<u128> = (0..200)
            .map(|_| {
                let t = std::time::Instant::now();
                f();
                t.elapsed().as_micros()
            })
            .collect();
        us.sort_unstable();
        (us[us.len() / 2], us[us.len() * 95 / 100])
    };
    let cmd = Command::new("/usr/bin/true");
    let launch = time(&mut || assert!(spawn(&cmd, &Opts::default()).unwrap().wait().unwrap().success()));
    let forked = time(&mut || {
        let mut c = Command::new("/usr/bin/true");
        // SAFETY: an empty hook; it only makes std fork
        unsafe { c.pre_exec(|| Ok(())) };
        assert!(c.status().unwrap().success());
    });
    let plain = time(&mut || assert!(Command::new("/usr/bin/true").status().unwrap().success()));
    eprintln!("LATENCY rss_bytes={} launcher={launch:?} fork_pre_exec={forked:?} std_command={plain:?} (median, p95 us)", big.len());
    std::hint::black_box(&big);
}
