//! A typed line at a real shell a program left without `ISIG`.

use super::*;

/// claude caught SIGTERM and exited 143 with the terminal still raw;
/// zsh keeps the settings a job leaves, so the Ctrl-C before the line
/// reached its line editor as a key: zsh without a binding for it
/// puts a literal `^C` on the line, and the line typed after it ran as
/// `^C/bin/echo`. The run kills the line instead, and the line runs.
#[test]
fn a_line_runs_at_a_shell_left_raw_where_ctrl_c_is_a_key() {
    use crate::plugins::pty_op::front;
    let tmp = marspot_term::test_env::sandbox_state_dir();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let shell = Shell::spawn("/bin/zsh", &["-f", "-i"], &root);
    let pid = shell.pty.child_pid();
    shell.type_in(b"PS1='P> '; setopt nobeep; echo SETUP-DONE\r");
    shell.wait_for(0, "SETUP-DONE");
    let mark = shell.len();
    shell.type_in(b"/bin/sh -c 'stty raw -echo; exit 143'; echo LEFT-RAW\r");
    shell.wait_for(mark, "LEFT-RAW");
    let deadline = Instant::now() + Duration::from_secs(10);
    while front::local_flags(pid).is_none_or(|f| f & libc::ISIG != 0) || front::of(pid) != front::Front::Shell {
        assert!(Instant::now() < deadline, "the shell never kept the raw settings: {:?}", front::local_flags(pid));
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(300));

    let line = PtyCommand::new("/bin/echo").arg("RAN-AFTER-RAW").to_bytes().unwrap();
    let mark = shell.len();
    let log = run(PtyOp::new("test.resume").shell_line(pid, line, "resume"), &shell);
    let after = shell.text()[mark..].to_string();
    assert!(log.iter().any(|l| l.contains("prompt_kept")), "{log:?} {after:?}");
    assert!(log.iter().any(|l| l.contains("outcome") && l.contains("Done")), "{log:?}");
    shell.wait_for(mark, "\nRAN-AFTER-RAW");
    assert!(!shell.text()[mark..].contains("no such file"), "{:?}", &shell.text()[mark..]);
}
