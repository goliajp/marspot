use super::*;
use marspot_term::exec_contract::ExecKind;
use std::io::BufRead;
use std::process::{Command, Stdio};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("marspot-lock-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("shell.lock")
}

fn front_path(lock: &Path) -> PathBuf {
    lock.with_file_name("front.sock")
}

fn held_by(path: &Path) -> Option<u32> {
    match claim(path).unwrap() {
        Claim::Held(pid) => pid,
        Claim::Ours(_) => panic!("the lock was free"),
    }
}

/// Run this test binary again as `role`, which the helper test
/// below acts out.
fn helper(role: &str, path: &Path) -> std::process::Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "instance::tests::helper_process", "--nocapture"])
        .env("MARSPOT_LOCK_ROLE", role)
        .env("MARSPOT_LOCK_PATH", path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

/// The line a helper prints once it has done its part.
fn said(child: &mut std::process::Child, key: &str) -> u32 {
    let out = std::io::BufReader::new(child.stdout.take().unwrap());
    for line in out.lines() {
        let line = line.unwrap();
        if let Some(v) = line.strip_prefix(key) {
            return v.trim().parse().unwrap();
        }
    }
    panic!("the helper never said {key}");
}

/// Not a test of its own: the other half of the tests below.
#[test]
fn helper_process() {
    use std::os::unix::process::CommandExt;
    let Ok(role) = std::env::var("MARSPOT_LOCK_ROLE") else { return };
    let path = PathBuf::from(std::env::var("MARSPOT_LOCK_PATH").unwrap());
    match role.as_str() {
        // hold the lock, start a child the way the shell starts
        // its own, and stay
        "hold" => {
            let Claim::Ours(_file) = claim(&path).unwrap() else { panic!("not free") };
            let mut child = Command::new("/bin/sleep").arg("60").spawn().unwrap();
            println!("child={}", child.id());
            let _ = child.wait();
        }
        // hold the lock, then become a new image of this binary
        "exec" => {
            let Claim::Ours(_file) = claim(&path).unwrap() else { panic!("not free") };
            let err = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "instance::tests::helper_process", "--nocapture"])
                .env("MARSPOT_LOCK_ROLE", "after-exec")
                .exec();
            panic!("exec failed: {err}");
        }
        "carry-resident" => carry(&path, ExecKind::ShellResident),
        "carry-identity" => carry(&path, ExecKind::ShellIdentity),
        "carried" => carried(&path),
        "claim" => claim_then_serve(&path),
        // hold the lock with no front socket, as a shell on its way
        // out does, then go
        "hold-then-leave" => {
            let Claim::Ours(_file) = claim(&path).unwrap() else { panic!("not free") };
            println!("holding={}", std::process::id());
            std::thread::sleep(Duration::from_millis(500));
        }
        // start as a launch of the app does
        "launch" => {
            hold_or_exit();
            println!("launched={}", std::process::id());
            std::thread::sleep(Duration::from_secs(60));
        }
        "after-exec" => {
            let Claim::Ours(_file) = claim(&path).unwrap() else { panic!("lost it across exec") };
            println!("held-again={}", std::process::id());
            std::thread::sleep(Duration::from_secs(60));
        }
        other => panic!("unknown role {other}"),
    }
}

/// Hold the lock and the front socket and hand both to a new image of
/// this binary through the exec the shell makes, which must find them
/// held without claiming or binding anew.
fn carry(path: &Path, kind: ExecKind) {
    use std::os::unix::process::CommandExt;
    assert!(take(path, &front_path(path), false).unwrap().is_none(), "not free");
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", "instance::tests::helper_process", "--nocapture"]).env("MARSPOT_LOCK_ROLE", "carried");
    carry_lock(&mut cmd);
    marspot_term::exec_contract::prepare_command_exec(kind, &mut cmd, &[]);
    panic!("exec failed: {}", cmd.exec());
}

fn carried(path: &Path) {
    let handed = front::take_handed();
    let _file = inherited_lock(path).expect("the lock was handed over");
    front::hold(&front_path(path), handed);
    let held = front::held().map(|l| l.as_raw_fd());
    assert!(handed.is_some() && held == handed, "the front socket was not handed over: {handed:?}, {held:?}");
    println!("carried={}", std::process::id());
    std::thread::sleep(Duration::from_secs(60));
}

/// Take the lock as a shell does at its start, then serve only when
/// told to, as one still registering does.
fn claim_then_serve(path: &Path) {
    assert!(take(path, &front_path(path), false).unwrap().is_none(), "not free");
    println!("claimed={}", std::process::id());
    let mut go = String::new();
    std::io::stdin().read_line(&mut go).unwrap();
    serve_front(|| println!("woken=1"));
    std::thread::sleep(Duration::from_secs(60));
}

/// A second claim is told who holds the lock, and the holder's
/// child does not keep it once the holder is gone -- the bench-lock
/// failure, where an inherited descriptor outlived its owner.
#[test]
fn a_second_claim_names_the_holder_and_a_child_does_not_keep_the_lock() {
    let path = scratch("child");
    let mut holder = helper("hold", &path);
    let child = said(&mut holder, "child=") as libc::pid_t;
    assert_eq!(held_by(&path), Some(holder.id()));
    holder.kill().unwrap();
    holder.wait().unwrap();
    // SAFETY: signal 0 only asks whether the pid exists.
    assert_eq!(unsafe { libc::kill(child, 0) }, 0, "the child is still running");
    let free = matches!(claim(&path).unwrap(), Claim::Ours(_));
    // SAFETY: the pid of the sleep the helper started and reported.
    unsafe { libc::kill(child, libc::SIGKILL) };
    assert!(free, "the holder's child kept the lock");
}

/// A launch cannot slip in while a shell that carries its lock
/// over is between two images, and the front socket crosses with it:
/// through the same contract the shell's own execs go through.
#[test]
fn a_carried_lock_is_held_through_the_exec() {
    for role in ["carry-resident", "carry-identity"] {
        let path = scratch(role);
        let mut holder = helper(role, &path);
        let pid = said(&mut holder, "carried=");
        assert_eq!(pid, holder.id(), "exec keeps the pid");
        assert_eq!(held_by(&path), Some(pid));
        holder.kill().unwrap();
        holder.wait().unwrap();
        assert!(matches!(claim(&path).unwrap(), Claim::Ours(_)), "the lock went with the process");
    }
}

/// The lock and the socket are taken together, before the shell
/// serves: a launch that finds the lock held right after the claim
/// has its request queued, where a dead shell's socket file left at
/// the path refused it, and answered once the holder serves.
#[test]
fn a_launch_right_after_the_claim_is_queued_not_refused() {
    use std::io::Write;
    let path = scratch("claim");
    // a previous shell's socket file, nobody listening on it
    drop(std::os::unix::net::UnixListener::bind(front_path(&path)).unwrap());
    assert!(marspot_term::uds_path::connect(front_path(&path)).is_err(), "the stale socket answered");
    let mut holder = helper("claim", &path);
    let mut out = std::io::BufReader::new(holder.stdout.take().unwrap()).lines().map_while(Result::ok);
    // the test harness prints its own lines first
    let claimed = out.by_ref().find(|l| l.starts_with("claimed="));
    assert_eq!(claimed, Some(format!("claimed={}", holder.id())));
    let mut launch = marspot_term::uds_path::connect(front_path(&path)).expect("refused right after the claim");
    launch.write_all(front::request(4242, std::iter::empty()).as_bytes()).unwrap();
    drop(launch);
    writeln!(holder.stdin.take().unwrap(), "serve").unwrap();
    let woken = out.find(|l| l.starts_with("woken="));
    holder.kill().unwrap();
    holder.wait().unwrap();
    assert_eq!(woken.as_deref(), Some("woken=1"));
}

/// A launch connects the moment it reads the holder's pid out of the
/// lock file, as a launch racing a shell a session just started does:
/// the socket must already be bound then, never bound a moment after
/// the pid is written.
#[test]
fn a_launch_that_reads_the_holders_pid_finds_the_socket_bound() {
    use std::os::unix::fs::FileExt;
    for round in 0..30 {
        let path = scratch(&format!("named-{round}"));
        drop(std::os::unix::net::UnixListener::bind(front_path(&path)).unwrap());
        let lock = File::options().read(true).write(true).create(true).truncate(false).open(&path).unwrap();
        let mut holder = helper("claim", &path);
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let mut buf = [0u8; 16];
        let named = loop {
            let n = lock.read_at(&mut buf, 0).unwrap();
            if std::str::from_utf8(&buf[..n]).ok().and_then(|t| t.trim().parse::<u32>().ok()) == Some(holder.id()) {
                break true;
            }
            if std::time::Instant::now() >= deadline {
                break false;
            }
        };
        let asked = marspot_term::uds_path::connect(front_path(&path));
        holder.kill().unwrap();
        holder.wait().unwrap();
        assert!(named, "round {round}: the holder never named itself");
        assert!(asked.is_ok(), "round {round}: the pid was readable before the socket was bound: {asked:?}");
    }
}

/// A launch that finds the lock held by a shell on its way out, its
/// front socket already gone, waits for the lock and becomes the app
/// instead of exiting with its request lost.
#[test]
fn a_launch_while_the_shell_leaves_takes_the_lock_when_it_goes() {
    let path = scratch("leaving");
    let mut holder = helper("hold-then-leave", &path);
    said(&mut holder, "holding=");
    let mut launch = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "instance::tests::helper_process", "--nocapture"])
        .env("MARSPOT_LOCK_ROLE", "launch")
        .env("MARSPOT_LOCK_PATH", &path)
        .env("MARSPOT_STATE_DIR", path.parent().unwrap())
        .env_remove(marspot_term::owner::HEIR_ENV)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let launched = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| said(&mut launch, "launched=")));
    holder.wait().unwrap();
    let _ = launch.kill();
    launch.wait().unwrap();
    assert_eq!(launched.ok(), Some(launch.id()), "the launch stood aside for a shell that was leaving");
}

#[test]
fn the_same_pid_holds_it_again_after_exec() {
    let path = scratch("exec");
    let mut holder = helper("exec", &path);
    let pid = said(&mut holder, "held-again=");
    assert_eq!(pid, holder.id(), "exec keeps the pid");
    assert_eq!(held_by(&path), Some(pid));
    holder.kill().unwrap();
    holder.wait().unwrap();
}
