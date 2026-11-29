//! An account switch: the codex in front is taken down and, as soon as
//! the shell is back, a line typed into it starts the next one, which
//! saves the settings it was handed, runs for a long while, and puts
//! them back before its farewell.

use super::*;
use std::path::PathBuf;

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The program after the switch, run from a file: once `look` appears
/// next to it, says whether it was handed output processing, stays raw
/// until `go` appears, then puts back what it was handed and prints
/// three bare lines.
const AFTER: &str = r#"while [ ! -e "$1/look" ]; do sleep 0.05; done
s=$(stty -g)
if stty -a | grep -q -- -opost; then h=0; else h=1; fi
stty raw -echo
printf 'TUI\r\n'
while [ ! -e "$1/go" ]; do sleep 0.05; done
stty "$s"
printf 'HANDED-OPOST-%s\r\n' "$h"
printf 'bye1\nbye2\nbye3\n'
"#;

fn dir(id: u64) -> Dir {
    let d = std::env::temp_dir().join(format!("marspot-switch-{}-{id:x}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("after.sh"), AFTER).unwrap();
    Dir(d)
}

/// The program before the switch: raw and drawing until `a-go` appears,
/// then it fails, leaving the terminal raw.
fn before(s: &mut LocalSession, d: &Dir) {
    let line = format!(
        "sh -c 'stty raw -echo; printf \"x\\r\\n\"; while [ ! -e {}/a-go ]; do sleep 0.05; done; exit 1'\r",
        d.0.display()
    );
    s.write(line.as_bytes()).unwrap();
    assert!(pump_until(s, |s| rows(s).iter().any(|r| r.trim_end() == "x")), "it drew:\n{}", screen(s));
    pump_for(s, Duration::from_millis(200));
}

/// What the switch does: the program in front is ended, the line is
/// cleared with Ctrl-C once the shell is in front, and the next
/// program's line is typed at the fresh prompt.
///
/// `seen`: the next program saves its settings only once the session
/// has seen it in front. Otherwise it goes on at once, and which comes
/// first is up to the scheduler: from the shell's hand-over to the
/// program's `stty -g` is a few milliseconds, and a loaded runner can
/// keep the session from looking for longer than that.
fn switch(s: &mut LocalSession, d: &Dir, seen: bool) {
    std::fs::write(d.0.join("a-go"), b"").unwrap();
    let shell = s.tty().1;
    // SAFETY: tcgetpgrp on this test's own pty master.
    let in_front = |s: &LocalSession| unsafe { libc::tcgetpgrp(s.tty().0) } == shell;
    assert!(pump_until(s, |s| in_front(s)), "the shell is back:\n{}", screen(s));
    s.write(b"\x03").unwrap();
    pump_for(s, Duration::from_millis(300));
    let at = d.0.display();
    let line = format!("printf '\\033[H\\033[2J'; ( cd '{at}' && exec sh ./after.sh '{at}' )\r");
    if !seen {
        std::fs::write(d.0.join("look"), b"").unwrap();
    }
    s.write(line.as_bytes()).unwrap();
    if seen {
        // SAFETY: tcgetpgrp on this test's own pty master.
        let front = |s: &LocalSession| unsafe { libc::tcgetpgrp(s.tty().0) };
        let looked = |s: &LocalSession| front(s) != shell && s.line_job_seen() == Some(front(s));
        assert!(pump_until(s, looked), "the session saw the next program:\n{}", screen(s));
        std::fs::write(d.0.join("look"), b"").unwrap();
    }
    assert!(pump_until(s, |s| rows(s).iter().any(|r| r.trim() == "TUI")), "the next program drew:\n{}", screen(s));
    // a long session in it
    pump_for(s, Duration::from_millis(1000));
}

fn quit(s: &mut LocalSession, d: &Dir) -> bool {
    std::fs::write(d.0.join("go"), b"").unwrap();
    assert!(
        pump_until(s, |s| rows(s).iter().any(|r| r.contains("bye3")) && at_prompt(s)),
        "the program quit and the prompt came back:\n{}",
        screen(s)
    );
    stacked(s, "bye1", "bye2") && stacked(s, "bye2", "bye3")
}

/// Whether the program after the switch was handed output processing.
fn handed_processing(s: &LocalSession) -> bool {
    rows(s).iter().any(|r| r.trim() == "HANDED-OPOST-1")
}

/// An update while the program before the switch runs: the next image
/// starts from what the manifest carries.
fn update(s: &mut LocalSession, d: &Dir) {
    let h = crate::handoff::L3Handoff {
        master_fd: 7,
        child_pid: 4242,
        listen_fd: 9,
        cols: 100,
        rows: 30,
        control_stream_fd: -1,
        marks: Default::default(),
        shadow: Default::default(),
        socket: None,
        line: s.line_carried(),
    };
    let path = d.0.join("manifest.tsv");
    crate::handoff::write_handoff_manifest(&h, &path).unwrap();
    s.forget_line();
    s.adopt_line(crate::handoff::read_handoff_manifest(&path).unwrap().line);
    // the new image's loop runs before the switch ends the program
    s.pump();
}

/// The switch, then the program's farewell, then a command at the
/// prompt after it: all from column 0.
///
/// Without `busy` the session has seen the program before it saves
/// what it was handed. With it, the session reads output but looks at
/// nothing for a while after Enter, and the program has saved what it
/// was handed and gone raw before the first look. Holding the session's thread up instead
/// holds the command up too: zsh hands its copy over with `TCSADRAIN`,
/// which waits for the echo of the line to be read.
fn switched(id: u64, updated: bool, busy: bool) {
    let _env = test_pane_env("/bin/zsh");
    let d = dir(id);
    let mut s = shell(id);
    before(&mut s, &d);
    if updated {
        update(&mut s, &d);
    }
    if busy {
        // long enough for a loaded runner to start the program and let it
        // save its settings before the session's first look
        s.enter_blind(Some(Duration::from_secs(2)));
    }
    switch(&mut s, &d, !busy);
    s.enter_blind(None);
    let ok = quit(&mut s, &d);
    assert!(ok, "stacked, repairs {:?}:\n{}", s.line_repairs(), screen(&s));
    assert_eq!(handed_processing(&s), !busy, "handed output processing unless it looked first:\n{}", screen(&s));
    s.write(b"/usr/bin/printf 'one\\ntwo\\n'\r").unwrap();
    assert!(pump_until(&mut s, |s| stacked(s, "one", "two") && at_prompt(s)), "the next command too:\n{}", screen(&s));
    if busy {
        // zsh copied what the program put back: the repair outlasts it
        commands_until_the_repair_is_over(&mut s);
    }
    assert_eq!(s.line_repairs(), (1, false));
}

#[test]
fn the_program_after_a_switch_prints_its_farewell_stacked() {
    switched(0xF8, false, false);
}

#[test]
fn the_program_after_a_switch_on_a_busy_machine_prints_its_farewell_stacked() {
    switched(0xF9, false, true);
}

/// The program before the switch was started under an earlier image:
/// the new one has never seen the shell in front. Without what the
/// manifest carries it owes nothing, the next program is handed the raw
/// settings zsh copied, and its farewell and every command after it
/// staircase.
#[test]
fn the_program_after_a_switch_that_followed_an_update_prints_its_farewell_stacked() {
    switched(0xFA, true, false);
}

/// The same after an update, with the program saving the settings
/// before the session looks: the farewell and the commands after it
/// are put right all the same.
#[test]
fn the_program_after_a_switch_that_followed_an_update_on_a_busy_machine_prints_its_farewell_stacked() {
    switched(0xFD, true, true);
}

/// `stty -opost` asked for before the update is what is carried: the
/// failed program owes nothing back, and the farewell's line feeds stay
/// bare.
#[test]
fn settings_asked_for_before_an_update_stay_after_a_switch() {
    let _env = test_pane_env("/bin/zsh");
    let d = dir(0xFB);
    let mut s = shell(0xFB);
    run(&mut s, "stty -opost");
    // the flags are kept at most every 100 ms: let a look after the
    // command keep them
    pump_for(&mut s, Duration::from_millis(150));
    run(&mut s, "");
    before(&mut s, &d);
    update(&mut s, &d);
    switch(&mut s, &d, false);
    assert!(!quit(&mut s, &d), "not stacked:\n{}", screen(&s));
    assert!(!handed_processing(&s), "it was handed what was asked for:\n{}", screen(&s));
    assert_eq!(s.line_repairs(), (0, false));
}

/// Saves the settings it was handed, then waits for `go` next to it;
/// says whether output processing was on by then, puts back what it
/// saved and prints three bare lines.
const SAVES_FIRST: &str = r#"s=$(stty -g)
printf '%s\n' "$s" > "$1/saved"
while [ ! -e "$1/go" ]; do sleep 0.05; done
if stty -a | grep -q -- -opost; then h=0; else h=1; fi
stty "$s"
printf 'HELD-OPOST-%s\r\n' "$h"
printf 'bye1\nbye2\nbye3\n'
"#;

/// A program that saved the damaged settings before the session got to
/// look -- a machine too busy to run the session until then -- is
/// repaired while it runs, and puts back what it saved on its way out.
/// zsh copies that when it ends: the repair goes on past it, and the
/// command after it prints from column 0.
#[test]
fn a_program_that_saved_the_settings_before_the_repair_does_not_end_it() {
    let _env = test_pane_env("/bin/zsh");
    let d = dir(0xFC);
    std::fs::write(d.0.join("saves.sh"), SAVES_FIRST).unwrap();
    let mut s = shell(0xFC);
    before(&mut s, &d);
    std::fs::write(d.0.join("a-go"), b"").unwrap();
    let shell = s.tty().1;
    // SAFETY: tcgetpgrp on this test's own pty master.
    let in_front = |s: &LocalSession| unsafe { libc::tcgetpgrp(s.tty().0) } == shell;
    assert!(pump_until(&mut s, |s| in_front(s) && s.line_repairs().1), "the shell is back:\n{}", screen(&s));
    s.enter_blind(Some(Duration::from_secs(2)));
    s.write(format!("sh {0}/saves.sh {0}\r", d.0.display()).as_bytes()).unwrap();
    let saved = d.0.join("saved");
    assert!(pump_until(&mut s, |_| std::fs::read_to_string(&saved).is_ok_and(|t| t.ends_with('\n'))));
    let text = std::fs::read_to_string(&saved).unwrap();
    let oflag = text.split(':').find_map(|f| f.strip_prefix("oflag="));
    let oflag = oflag.and_then(|h| libc::tcflag_t::from_str_radix(h, 16).ok());
    assert_eq!(oflag.map(|o| o & libc::OPOST), Some(0), "it saved the damaged settings: {text}");
    pump_for(&mut s, Duration::from_millis(400));
    s.enter_blind(None);
    assert!(quit(&mut s, &d), "stacked, repairs {:?}:\n{}", s.line_repairs(), screen(&s));
    assert!(rows(&s).iter().any(|r| r.trim() == "HELD-OPOST-1"), "it was repaired while it ran:\n{}", screen(&s));
    s.write(b"/usr/bin/printf 'one\\ntwo\\n'\r").unwrap();
    assert!(pump_until(&mut s, |s| stacked(s, "one", "two") && at_prompt(s)), "the next command too:\n{}", screen(&s));
    commands_until_the_repair_is_over(&mut s);
    assert_eq!(s.line_repairs(), (1, false));
}
