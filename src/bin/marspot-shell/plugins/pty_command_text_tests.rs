//! A text argument typed at a real zsh and bash prompt reaches the
//! program whole.

use super::super::PtyCommand;
use super::Shell;
use std::time::{Duration, Instant};

/// A text argument holding a newline, a tab, a single quote, a
/// backslash, a `$` and history's `!` reaches the program exactly as
/// given, typed into zsh and into bash (3.2 on macOS) at their prompts.
#[test]
fn a_text_argument_reaches_the_program_whole_in_zsh_and_bash() {
    let values = ["line one\nline\ttwo: it's \\ $HOME `x` !! !$ wow!", "no newline: it's !! !-1 here!"];
    let shells = [("/bin/zsh", &["-f", "-i"][..]), ("/bin/bash", &["--norc", "--noprofile", "-i"][..])];
    for ((program, args), value) in shells.into_iter().flat_map(|s| values.map(move |v| (s, v))) {
        let tmp = marspot_term::test_env::sandbox_state_dir();
        let out = tmp.path().join("argv.txt");
        let shell = Shell::spawn(program, args, tmp.path());
        shell.type_in(b"PS1='P> '; echo READY\r");
        shell.wait_for(0, "READY");
        let line = PtyCommand::new("/bin/sh")
            .arg("-c")
            .text_arg("printf %s \"$1\" > \"$2\"")
            .arg("x")
            .text_arg(value)
            .text_arg(out.display().to_string())
            .to_bytes()
            .expect("a line");
        shell.type_in(&line);
        let deadline = Instant::now() + Duration::from_secs(30);
        while std::fs::read_to_string(&out).map_or(true, |t| t != value) {
            assert!(Instant::now() < deadline, "{program}: never wrote {value:?}; output:\n{}", shell.text());
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
