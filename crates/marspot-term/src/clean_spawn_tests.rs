use super::*;
use crate::fd_window::{Seen, child_inside_window};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

/// A pipe made the two steps std's piped stdin, stdout and stderr take
/// on macOS (`pipe`, then `FD_CLOEXEC`), with `between` in the middle.
/// std's own window cannot be paused from outside, so the test makes
/// the same one.
fn pipe_in_two_steps(between: &mut dyn FnMut(RawFd)) {
    let mut fds = [0; 2];
    assert_eq!(unsafe { marspot_sys::pipe(fds.as_mut_ptr()) }, 0);
    between(fds[1]);
    for fd in fds {
        unsafe {
            marspot_sys::fcntl(fd, marspot_sys::F_SETFD, marspot_sys::FD_CLOEXEC);
            marspot_sys::close(fd);
        }
    }
}

#[test]
fn a_child_started_inside_a_piped_stdio_window_takes_nothing() {
    // plain: the window is real and std's own child lands in it
    assert_eq!(child_inside_window(pipe_in_two_steps), Seen { plain: true, clean: false });
}

#[test]
fn a_kept_descriptor_reaches_the_child() {
    let (ours, _theirs) = UnixStream::pair().unwrap();
    let fd = ours.as_raw_fd();
    let mut sh = Command::new("/bin/sh");
    sh.arg("-c").arg("ls /dev/fd | grep -qx 9 && printf open; true").stdout(Stdio::piped());
    // SAFETY: dup2 only, async-signal-safe
    unsafe {
        sh.pre_exec(move || {
            if marspot_sys::dup2(fd, 9) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let out = spawn_keeping(&mut sh, &[9]).unwrap().wait_with_output().unwrap();
    assert_eq!(out.stdout, b"open");
}

#[test]
fn a_failed_exec_is_still_reported() {
    assert!(spawn(&mut Command::new("/nonexistent/marspot-session")).is_err(), "the spawn must fail, not look like it worked");
}

#[test]
fn output_captures_and_status_inherits() {
    let out = output(Command::new("/bin/echo").arg("x")).unwrap();
    assert_eq!(out.stdout, b"x\n");
    assert!(status(Command::new("/usr/bin/true").stdout(Stdio::null())).unwrap().success());
    assert!(!status(&mut Command::new("/usr/bin/false")).unwrap().success());
}

/// A spawn returns only once its child exec'd. A child that is slow to
/// get there (here: two seconds in `pre_exec`; in life the first exec of
/// a new binary) holds up no other thread's spawn or descriptor creation.
#[test]
fn a_slow_child_exec_holds_up_no_other_spawn() {
    let (mut told, tell) = UnixStream::pair().unwrap();
    let tell = tell.as_raw_fd();
    let slow = std::thread::spawn(move || {
        let mut cmd = Command::new("/usr/bin/true");
        // SAFETY: write and nanosleep, both async-signal-safe
        unsafe {
            cmd.pre_exec(move || {
                marspot_sys::write(tell, b"x".as_ptr().cast(), 1);
                std::thread::sleep(Duration::from_secs(2));
                Ok(())
            });
        }
        let started = Instant::now();
        let mut child = spawn(&mut cmd).unwrap();
        let returned = Instant::now();
        child.wait().unwrap();
        (returned, returned - started)
    });
    // the slow child is inside its pre_exec now
    told.read_exact(&mut [0]).unwrap();
    let started = Instant::now();
    let mut quick = spawn(&mut Command::new("/usr/bin/true")).unwrap();
    let pair = crate::exec_lock::pair().unwrap();
    let returned = Instant::now();
    quick.wait().unwrap();
    drop(pair);
    let (slow_returned, slow_took) = slow.join().unwrap();
    assert!(slow_took >= Duration::from_secs(2), "the slow spawn waited for its child's exec: {slow_took:?}");
    assert!(returned < slow_returned, "the quick spawn returned while the slow one was still waiting");
    assert!(returned - started < Duration::from_secs(1), "the quick spawn took {:?}", returned - started);
}
