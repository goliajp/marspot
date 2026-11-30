//! A raw-mode program that exits non-zero, and the commands after it,
//! with the session's looks put where a slow machine puts them.

use super::*;

/// Puts the terminal in raw mode, draws and exits 3 once `go` is
/// opened; returns once the session has seen it in front, as it sees a
/// full-screen program that draws.
fn failing_raw_program(s: &mut LocalSession, gate: &Gate) {
    s.write(format!("sh -c 'stty raw -echo; printf x; {}; exit 3'\r", gate.wait("go")).as_bytes()).unwrap();
    assert!(pump_until(s, job_seen), "the session saw the raw-mode program:\n{}", screen(s));
}

/// A program that exits non-zero with the terminal raw crashed, but
/// nothing says its other settings were not meant: only the output
/// side is put back.
#[test]
fn a_failed_exit_gets_only_its_output_flags_back() {
    let _env = test_pane_env("/bin/zsh");
    let mut s = shell(0xE5);
    let gate = Gate::new();
    failing_raw_program(&mut s, &gate);
    gate.open("go");
    assert!(
        pump_until(&mut s, |s| s.line_repairs().0 == 1 && at_prompt(s)),
        "the repair started:\n{}",
        screen(&s)
    );
    s.write(b"/usr/bin/printf 'one\\ntwo\\n'\r").unwrap();
    assert!(pump_until(&mut s, |s| stacked(s, "one", "two")), "output is processed again:\n{}", screen(&s));
    assert_eq!(s.pty_flags().2 & libc::ISIG, 0, "the signal flag is not ours to guess");
}

/// bash keeps no copy: readline saves the raw settings a failed
/// program left when its prompt starts, and puts them back for the
/// command. The flags have to go back between Enter and the command.
#[test]
fn a_failed_exit_under_bash_does_not_leave_the_next_command_staircasing() {
    let _env = test_pane_env("/bin/bash");
    let mut s = shell(0xE9);
    let gate = Gate::new();
    failing_raw_program(&mut s, &gate);
    gate.open("go");
    assert!(
        pump_until(&mut s, |s| s.line_repairs().0 == 1 && at_prompt(s)),
        "the repair started:\n{}",
        screen(&s)
    );
    // the program also left echo off, which is not ours to put back:
    // readline then prints neither the line nor a newline, and the
    // output starts on the prompt's row
    let under = |s: &LocalSession, first: &str, second: &str| {
        rows(s).windows(2).any(|w| w[0].trim_end().ends_with(first) && w[1].trim_end() == second)
    };
    // on a loaded machine bash 3.2 can print "child setpgid ...: Operation
    // not permitted" on the prompt's row first: its child and it both
    // set the job's group, and the loser of that race says so
    let first = |s: &LocalSession| under(s, "$ one", "two") || stacked(s, "one", "two");
    // the command's own process waits, before its exec, until the
    // session has seen it: between bash's fork and the exec is a few
    // milliseconds, and a slow session looks later than that
    let fifo = gate.fifo("one");
    s.write(format!("( read go < {}; exec /usr/bin/printf 'one\\ntwo\\n' )\r", fifo.display()).as_bytes()).unwrap();
    assert!(pump_until(&mut s, job_seen), "the session saw the command before its exec:\n{}", screen(&s));
    gate.release(&fifo);
    assert!(pump_until(&mut s, |s| first(s) && at_prompt(s)), "the first command:\n{}", screen(&s));
    s.write(b"/usr/bin/printf 'three\\nfour\\n'\r").unwrap();
    let later = |s: &LocalSession| under(s, "$ three", "four") || stacked(s, "three", "four");
    assert!(pump_until(&mut s, later), "later commands too:\n{}", screen(&s));
}

/// Up to the prompt after a raw-mode program exited non-zero, with
/// no look between its end and that prompt: bash's readline saved
/// the raw settings and hands them to every command from here, and
/// zsh copied them.
pub(super) fn shell_holding_the_raw_settings(id: u64) -> LocalSession {
    let mut s = shell(id);
    let gate = Gate::new();
    failing_raw_program(&mut s, &gate);
    s.blind(true);
    gate.open("go");
    let back = pump_until(&mut s, shell_back);
    s.blind(false);
    assert!(back, "the shell's prompt came back unseen:\n{}", screen(&s));
    assert!(
        pump_until(&mut s, |s| s.line_repairs().0 == 1 && at_prompt(s)),
        "the repair started:\n{}",
        screen(&s)
    );
    s
}

/// The group `pid_file` names, once written, has nobody left in it.
fn gone(pid_file: &std::path::Path) -> bool {
    let text = std::fs::read_to_string(pid_file).unwrap_or_default();
    let pid = text.strip_suffix('\n').and_then(|p| p.parse::<libc::pid_t>().ok());
    pid.is_some_and(super::super::exits::ended)
}

/// Types `line` with no look from its Enter until `done`. Under bash
/// the session's thread is held up; zsh hands its copy over with
/// `TCSADRAIN`, which waits for the echo of the line to be read, so
/// there the session reads output and looks at nothing instead.
fn enter_unlooked(s: &mut LocalSession, shell_path: &str, line: &str, mut done: impl FnMut() -> bool + Send + 'static) {
    if shell_path.ends_with("bash") {
        s.enter_stalls(Some(Box::new(done)));
        s.write(line.as_bytes()).unwrap();
        s.enter_stalls(None);
        return;
    }
    s.blind(true);
    s.write(line.as_bytes()).unwrap();
    let reached = pump_until(s, |_| done());
    s.blind(false);
    assert!(reached, "the command got as far as the test needs:\n{}", screen(s));
}

/// A machine too busy for the session to look between Enter and the
/// command's exec, and for the shell to take the terminal back when
/// the command has ended: the command stops the shell before it
/// prints, so its output is read while it is still the foreground
/// group and gone. A program that has exited chose nothing.
fn a_command_that_ended_before_any_look_does_not_staircase(shell_path: &str, id: u64) {
    let _env = test_pane_env(shell_path);
    let mut s = shell_holding_the_raw_settings(id);
    let pane_shell = s.tty().1;
    let gate = Gate::new();
    let pid_file = gate.0.join("pid");
    let line = format!("/bin/zsh -c 'echo $$ > {}; kill -STOP $PPID; printf \"three\\nfour\\n\"'\r", pid_file.display());
    // no look from Enter until the command has exited
    enter_unlooked(&mut s, shell_path, &line, move || gone(&pid_file));
    let printed = pump_until(&mut s, |s| rows(s).iter().any(|r| r.trim() == "four"));
    // SAFETY: the shell of this test's own pane, stopped by the line above.
    unsafe { libc::kill(pane_shell, libc::SIGCONT) };
    assert!(printed, "the command printed:\n{}", screen(&s));
    let under = |s: &LocalSession, first: &str, second: &str| {
        rows(s).windows(2).any(|w| w[0].trim_end().ends_with(first) && w[1].trim_end() == second)
    };
    assert!(
        under(&s, "$ three", "four") || stacked(&s, "three", "four"),
        "newline returned the carriage:\n{}",
        screen(&s)
    );
    assert!(pump_until(&mut s, at_prompt), "the prompt came back:\n{}", screen(&s));
}

#[test]
fn a_command_that_ended_before_any_look_under_bash_does_not_staircase() {
    a_command_that_ended_before_any_look_does_not_staircase("/bin/bash", 0xEB);
}

#[test]
fn a_command_that_ended_before_any_look_under_zsh_does_not_staircase() {
    a_command_that_ended_before_any_look_does_not_staircase("/bin/zsh", 0xEE);
}

/// The same two missed looks, and the command is the program that
/// failed, started again: it sets raw mode itself, under bash to the
/// very settings it was handed. Those are its own, and neither they
/// nor what it draws are touched.
fn a_raw_program_restarted_before_any_look_keeps_its_raw_mode(shell_path: &str, id: u64) {
    let _env = test_pane_env(shell_path);
    let mut s = shell_holding_the_raw_settings(id);
    let gate = Gate::new();
    let drawn = gate.0.join("drawn");
    let line = format!(
        "sh -c 'stty raw -echo; printf \"UP\\ndown\"; : > {}; {}; exit 3'\r",
        drawn.display(),
        gate.wait("go")
    );
    // no look from Enter until the program has gone raw and drawn
    enter_unlooked(&mut s, shell_path, &line, move || drawn.exists());
    assert!(
        pump_until(&mut s, |s| rows(s).iter().any(|r| r.trim() == "down")),
        "the program drew:\n{}",
        screen(&s)
    );
    assert_eq!(s.pty_flags().1 & libc::OPOST, 0, "it still has the terminal raw");
    let stepped = rows(&s).windows(2).any(|w| w[0].trim_end().ends_with("UP") && w[1].starts_with(' ') && w[1].trim() == "down");
    assert!(stepped, "its line feed moved down and nothing else:\n{}", screen(&s));
    gate.open("go");
    let (master, shell) = s.tty();
    // SAFETY: tcgetpgrp on this test's own pty master.
    let ended = pump_until(&mut s, |_| unsafe { libc::tcgetpgrp(master) } == shell);
    assert!(ended, "it exited:\n{}", screen(&s));
}

#[test]
fn a_raw_program_restarted_under_bash_before_any_look_keeps_its_raw_mode() {
    a_raw_program_restarted_before_any_look_keeps_its_raw_mode("/bin/bash", 0xEC);
}

#[test]
fn a_raw_program_restarted_under_zsh_before_any_look_keeps_its_raw_mode() {
    a_raw_program_restarted_before_any_look_keeps_its_raw_mode("/bin/zsh", 0xEF);
}
