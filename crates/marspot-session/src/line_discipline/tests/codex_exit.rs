//! A full-screen program that puts back the settings it started with and
//! then prints its farewell, as codex does on quit: the lines come out
//! as the terminal it was handed processes them.

use super::*;

/// Saves the settings, goes raw and draws, and once `go` is opened
/// puts the saved settings back and prints three lines with bare line
/// feeds. `first` runs before anything, standing for settings it was
/// handed. It says `HANDED-RAW` when what it put back has no output
/// processing.
fn quit_after(first: &str, gate: &Gate) -> String {
    format!(
        "sh -c '{first} s=$(stty -g); stty raw -echo; printf \"TUI\\r\\n\"; {}; stty $s; \
         stty -a | grep -q -- -opost && printf \"HANDED-RAW\\r\\n\"; printf \"bye1\\nbye2\\nbye3\\n\"; exit 0'",
        gate.wait("go")
    )
}

fn drew(s: &LocalSession) -> bool {
    rows(s).iter().any(|r| r.trim() == "TUI")
}

/// The program has drawn and the session has seen it in front, as a
/// long session in it would: then it is told to quit.
fn quit_once_seen(s: &mut LocalSession, gate: &Gate) {
    assert!(pump_until(s, |s| drew(s) && job_seen(s)), "it drew and the session saw it:\n{}", screen(s));
    gate.open("go");
}

/// The three lines on three rows from column 0, and the prompt after.
fn farewell_stacked(s: &mut LocalSession, first: &str) -> bool {
    let gate = Gate::new();
    s.write(format!("{}\r", quit_after(first, &gate)).as_bytes()).unwrap();
    quit_once_seen(s, &gate);
    farewell_seen_stacked(s)
}

fn farewell_seen_stacked(s: &mut LocalSession) -> bool {
    assert!(
        pump_until(s, |s| rows(s).iter().any(|r| r.contains("bye3")) && at_prompt(s)),
        "the program quit and the prompt came back:\n{}",
        screen(s)
    );
    stacked(s, "bye1", "bye2") && stacked(s, "bye2", "bye3")
}

fn handed_raw(s: &LocalSession) -> bool {
    rows(s).iter().any(|r| r.trim() == "HANDED-RAW")
}

#[test]
fn a_program_that_restores_before_its_farewell_prints_it_stacked() {
    let _env = test_pane_env("/bin/zsh");
    let mut s = shell(0xF0);
    assert!(farewell_stacked(&mut s, ""), "stacked:\n{}", screen(&s));
}

/// zsh's prompt after a killed raw-mode program, and the next command is
/// the program started again: it saves what it is handed and puts it
/// back before its farewell.
#[test]
fn a_program_started_after_a_kill_prints_its_farewell_stacked() {
    let _env = test_pane_env("/bin/zsh");
    let mut s = shell(0xF1);
    let pid = raw_program(&mut s);
    kill_and_wait(&mut s, pid, libc::SIGTERM, true);
    let ok = farewell_stacked(&mut s, "");
    assert!(ok, "stacked, repairs {:?}:\n{}", s.line_repairs(), screen(&s));
}

/// While output processing is owed after a failed raw-mode program, the
/// next program is handed settings without it (it clears `OPOST` itself
/// here, standing for a damaged copy reaching it) and the session is too
/// busy to look before it saved them and went raw: it puts them back,
/// canonical but unprocessed, and what it prints then is put right as
/// read.
#[test]
fn a_program_handed_unprocessed_settings_while_they_are_owed_prints_its_farewell_stacked() {
    let _env = test_pane_env("/bin/zsh");
    let mut s = shell_holding_the_raw_settings(0xF2);
    let gate = Gate::new();
    // no look until it has saved its settings and drawn: a look between
    // its `stty -opost` and its save puts the owed flags back and it
    // saves processed ones
    s.blind(true);
    s.write(format!("{}\r", quit_after("stty -opost;", &gate)).as_bytes()).unwrap();
    let drawn = pump_until(&mut s, drew);
    s.blind(false);
    assert!(drawn, "it drew:\n{}", screen(&s));
    // seen in raw mode after its exec, it is left alone from here
    quit_once_seen(&mut s, &gate);
    let ok = farewell_seen_stacked(&mut s);
    assert!(handed_raw(&s), "it put back settings without output processing:\n{}", screen(&s));
    assert!(ok, "stacked, repairs {:?}:\n{}", s.line_repairs(), screen(&s));
}

/// Settings someone asked for are what the program is handed and puts
/// back: its bare line feeds move down and keep the column, as on any
/// terminal.
#[test]
fn a_farewell_under_settings_asked_for_keeps_its_line_feeds_bare() {
    let _env = test_pane_env("/bin/zsh");
    let mut s = shell(0xF3);
    run(&mut s, "stty -opost");
    assert!(!farewell_stacked(&mut s, ""), "not stacked:\n{}", screen(&s));
    assert!(handed_raw(&s), "it put back settings without output processing:\n{}", screen(&s));
    let stepped = rows(&s).windows(2).any(|w| w[0].trim_end().ends_with("bye1") && w[1].trim() == "bye2" && w[1].starts_with("    "));
    assert!(stepped, "the line feed moved down and nothing else:\n{}", screen(&s));
    assert_eq!(s.line_repairs(), (0, false));
}
