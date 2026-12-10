//! A profile made after a pane's shell started is switched to without
//! that shell learning anything: the line names the directory itself,
//! and the shell only has to find `claude` on its PATH.

use super::*;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};

fn the_line(op: &pty_op::PtyOp) -> String {
    op.steps
        .iter()
        .find_map(|s| match &s.kind {
            pty_op::StepKind::Send(b) if s.label == "resume" => Some(String::from_utf8_lossy(b).into_owned()),
            _ => None,
        })
        .expect("the switch types a line")
}

/// zsh without any rc file, so there is no `claudeN` alias and no
/// function: what the line needs must be on it.
#[test]
fn a_profile_made_after_the_shell_started_is_switched_to() {
    let _state = sandbox_state_dir();
    let home = std::env::temp_dir().join(format!(
        "marspot-new-profile-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos()
    ));
    let bin = home.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let stand_in = bin.join("claude");
    fs::write(&stand_in, "#!/bin/sh\nprintf '%s\\n' \"$CLAUDE_CONFIG_DIR\" \"$PWD\" \"$@\" > \"$HOME/ran\"\n").unwrap();
    fs::set_permissions(&stand_in, fs::Permissions::from_mode(0o755)).unwrap();
    let mut shell = Command::new("/bin/zsh")
        .arg("-f")
        .env_clear()
        .env("HOME", &home)
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("zsh");
    let mut to = shell.stdin.take().unwrap();
    let mut from = BufReader::new(shell.stdout.take().unwrap());
    writeln!(to, "print -r -- started").unwrap();
    let mut said = String::new();
    from.read_line(&mut said).unwrap();
    assert_eq!(said, "started\n", "the shell is up before the profile exists");

    let config = profiles::profile_dir(&home, 11);
    fs::create_dir_all(&config).unwrap();
    let project = home.join("project");
    fs::create_dir_all(&project).unwrap();
    let op = profile_cycle_op_in(&config, None, "u-1", true, 11, fid(4242), None, 4200, project.to_str(), &known(), 0)
        .expect("a switch to the new profile");
    let line = the_line(&op);
    assert!(!line.contains("claude11"), "no alias on the line: {line}");
    // a pipe, not a tty: the return a pane is typed ends no line here
    writeln!(to, "{}", line.trim_end_matches('\r')).unwrap();
    drop(to);
    let status = shell.wait().expect("the shell ends");
    assert!(status.success(), "{status:?}: {line}");

    let ran = fs::read_to_string(home.join("ran")).expect("the stand-in claude ran");
    let ran: Vec<&str> = ran.lines().collect();
    assert_eq!(ran[0], config.to_str().unwrap(), "CLAUDE_CONFIG_DIR is the new profile");
    assert_eq!(fs::canonicalize(ran[1]).unwrap(), fs::canonicalize(&project).unwrap(), "run where the session lives");
    let args = &ran[2..];
    assert!(args.windows(2).any(|w| w == ["--resume", "u-1"]), "{args:?}");
    assert!(args.contains(&"--model"), "{args:?}");
    fs::remove_dir_all(&home).unwrap();
}
