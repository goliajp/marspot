//! The guard driven by hand, in the order a slow machine sees
//! things: the test plays the shell on a pty nothing runs on.

use super::super::*;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::process::Command;

const SHELL: libc::pid_t = 1;

fn pty() -> (OwnedFd, OwnedFd) {
    let (mut master, mut slave) = (0, 0);
    // SAFETY: openpty fills the two descriptors; no name, settings or size asked for.
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(rc, 0);
    // SAFETY: both were just opened and nothing else owns them.
    unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) }
}

/// What the shell or a program would set: `canon` is off at a
/// line editor's prompt, `processed` off is what a raw-mode
/// program leaves.
fn put(master: RawFd, canon: bool, processed: bool) {
    let mut t = termios(master).unwrap();
    t.c_lflag = if canon { t.c_lflag | libc::ICANON } else { t.c_lflag & !libc::ICANON };
    if processed {
        t.c_oflag |= libc::OPOST | libc::ONLCR;
        t.c_lflag |= libc::ISIG;
    } else {
        t.c_oflag &= !libc::OPOST;
        t.c_lflag &= !libc::ISIG;
    }
    // SAFETY: tcsetattr on the pty this test opened.
    assert_eq!(unsafe { libc::tcsetattr(master, libc::TCSANOW, &t) }, 0);
}

fn processed(master: RawFd) -> bool {
    termios(master).unwrap().c_oflag & libc::OPOST != 0
}

/// Up to zsh's prompt after a raw-mode program was killed.
fn after_a_kill(master: RawFd) -> LineGuard {
    let mut g = LineGuard::default();
    put(master, false, true);
    g.saw(master, SHELL, SHELL, 0, Instant::now());
    let mut program = Command::new("/bin/sleep").arg("30").spawn().unwrap();
    let pid = program.id() as libc::pid_t;
    g.saw(master, pid, SHELL, 0, Instant::now());
    put(master, false, false);
    // SAFETY: the child this test just started.
    unsafe { libc::kill(pid, libc::SIGTERM) };
    program.wait().unwrap();
    // zsh's editor starts again from the settings it copied
    g.saw(master, SHELL, SHELL, 0, Instant::now());
    assert!(g.pending() && processed(master), "the repair began");
    g
}

/// A job first seen once it had exited: zsh may have copied the
/// settings already, and its having the terminal in order now
/// says nothing about that copy.
#[test]
fn a_job_seen_in_order_only_after_it_exited_does_not_end_the_repair() {
    let (m, _slave) = pty();
    let m = m.as_raw_fd();
    let mut g = after_a_kill(m);
    let mut job = Command::new("/usr/bin/true").spawn().unwrap();
    let pid = job.id() as libc::pid_t;
    // SAFETY: waits for the child this test started to exit, and
    // leaves it unreaped, as the shell's job still is when seen.
    let exited = unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT)
    };
    assert_eq!(exited, 0);
    put(m, true, true);
    g.saw(m, pid, SHELL, 0, Instant::now());
    job.wait().unwrap();
    // the editor starts again from the copy taken before
    put(m, false, false);
    g.saw(m, SHELL, SHELL, 0, Instant::now());
    assert!(g.pending() && processed(m), "the prompt is still repaired");
}

/// The shell's next write may be microseconds away, and a write
/// made across it undoes it: with the shell in front, a canonical
/// terminal is left to it.
#[test]
fn a_canonical_terminal_is_not_written_to_under_the_shell() {
    let (m, _slave) = pty();
    let m = m.as_raw_fd();
    let mut g = after_a_kill(m);
    put(m, true, false);
    g.wrote_input(m, SHELL, b"cd /\r");
    g.saw(m, SHELL, SHELL, 0, Instant::now());
    assert!(!processed(m) && g.pending());
    assert!(g.output_is_raw(m, SHELL), "what a command prints meanwhile is put right as read");
}

#[test]
fn output_the_shell_has_just_written_survives_the_repair() {
    let (m, slave) = pty();
    let m = m.as_raw_fd();
    put(m, false, false);
    let prompt = b"prompt% ";
    // SAFETY: a write to the pty this test opened.
    let n = unsafe { libc::write(slave.as_raw_fd(), prompt.as_ptr().cast(), prompt.len()) };
    assert_eq!(n, prompt.len() as isize);
    assert_eq!(put_back(m, SHELL, ALL, false), Some(false));
    let mut got = [0u8; 64];
    // SAFETY: the same pty, read into a buffer of that size without
    // waiting for output that is gone.
    let n = unsafe {
        libc::fcntl(m, libc::F_SETFL, libc::O_NONBLOCK);
        libc::read(m, got.as_mut_ptr().cast(), got.len())
    };
    assert_eq!(&got[..n.max(0) as usize], prompt);
}

/// However many there are: each leaves the shell's copy damaged.
#[test]
fn commands_gone_before_any_look_get_the_prompt_repaired_and_the_repair_stays() {
    let (m, _slave) = pty();
    let m = m.as_raw_fd();
    let mut g = after_a_kill(m);
    for _ in 0..8 {
        // the shell applies its damaged copy for the command
        put(m, true, false);
        g.wrote_input(m, SHELL, b"ls\r");
        // it ran and ended unseen; the shell copied what it left
        // and its editor started again
        put(m, false, false);
        g.saw(m, SHELL, SHELL, 0, Instant::now());
        assert!(processed(m) && g.pending());
    }
}

/// A loaded machine: the shell reads the line long after it was
/// entered. Until it has, a prompt with nothing missing says
/// nothing about the copy the shell is about to apply.
#[test]
fn a_shell_late_to_read_the_line_still_gets_its_command_repaired() {
    let (m, slave) = pty();
    let m = m.as_raw_fd();
    let mut g = after_a_kill(m);
    let line = b"ls\r";
    // SAFETY: writes to and reads from the pty this test opened.
    assert_eq!(unsafe { libc::write(m, line.as_ptr().cast(), line.len()) }, 3);
    g.wrote_input(m, SHELL, line);
    g.saw(m, SHELL, SHELL, 0, Instant::now() + 100 * HOT_FOR);
    assert!(g.pending(), "the line is still unread");
    let mut got = [0u8; 8];
    // SAFETY: as above.
    assert_eq!(unsafe { libc::read(slave.as_raw_fd(), got.as_mut_ptr().cast(), got.len()) }, 3);
    put(m, true, false);
    g.saw(m, SHELL, SHELL, 0, Instant::now() + 101 * HOT_FOR);
    assert!(g.pending() && g.output_is_raw(m, SHELL), "the command's output is still put right");
}

/// A shell that keeps no copy never shows one: the lines it read
/// are counted, and the repair ends with the count, not a clock.
#[test]
fn lines_that_show_nothing_end_the_repair_by_their_number() {
    let (m, _slave) = pty();
    let m = m.as_raw_fd();
    let mut g = after_a_kill(m);
    for _ in 0..SETTLED_AFTER_LINES {
        assert!(g.pending());
        g.wrote_input(m, SHELL, b"ls\r");
        g.saw(m, SHELL, SHELL, 0, Instant::now() + Duration::from_secs(3600));
    }
    assert!(g.pending(), "the last line may still show a copy");
    g.wrote_input(m, SHELL, b"ls\r");
    assert!(!g.pending());
}

/// Lines that showed nothing say the shell holds good settings
/// only while none of what is owed went missing between them.
#[test]
fn a_damaged_copy_seen_between_quiet_lines_starts_their_count_again() {
    let (m, _slave) = pty();
    let m = m.as_raw_fd();
    let mut g = after_a_kill(m);
    let quiet_line = |g: &mut LineGuard| {
        g.wrote_input(m, SHELL, b"ls\r");
        g.saw(m, SHELL, SHELL, 0, Instant::now() + Duration::from_secs(3600));
    };
    quiet_line(&mut g);
    quiet_line(&mut g);
    // the editor starts again from a copy that is still damaged
    put(m, false, false);
    g.saw(m, SHELL, SHELL, 0, Instant::now());
    assert!(processed(m), "the prompt is repaired");
    for _ in 0..SETTLED_AFTER_LINES {
        quiet_line(&mut g);
        assert!(g.pending());
    }
    quiet_line(&mut g);
    assert!(!g.pending());
}

/// What the first command printed before any look is put right
/// as it is read, for as long as the repair lasts.
#[test]
fn output_is_given_its_carriage_returns_while_they_are_owed() {
    let (m, _slave) = pty();
    let m = m.as_raw_fd();
    let mut g = after_a_kill(m);
    put(m, true, false);
    assert!(g.output_is_raw(m, SHELL));
    assert_eq!(with_carriage_returns(b"one\ntwo\r\n\n".to_vec()), b"one\r\ntwo\r\n\r\n");
    g.end_repair();
    assert!(!g.output_is_raw(m, SHELL));
}
