//! A usage-limit panel drawn again with the same words after claude
//! took a new turn is a new panel: the transcript's turn records, not
//! its other writes, tell it from the panel first seen.

use super::{H, kept, log, scratch, session_panel};
use super::super::limit_panels::{claude, frame};
use crate::plugins::claudecode::limit_panel::first::{FirstSeen, PANELS_FILE, Row, TURNS_FILE, Turn, decode, decode_turns, last_turn};
use crate::plugins::claudecode::limit_reset::local;
use crate::plugins::claudecode::refusal::Window;

/// Transcript records as claude writes them, their text left out: a
/// prompt, a reply (`<synthetic>` for a refusal), and the two user
/// records `/model` writes, which carry no `origin`.
fn prompt(uuid: &str, at: i64) -> String {
    format!(r#"{{"parentUuid":"p","isSidechain":false,"type":"user","message":{{"role":"user","content":"go on"}},"uuid":"{uuid}","timestamp":"{}","origin":{{"kind":"human"}}}}"#, iso(at))
}

fn refused(uuid: &str, at: i64) -> String {
    format!(r#"{{"parentUuid":"p","isSidechain":false,"type":"assistant","message":{{"model":"<synthetic>","role":"assistant","content":[{{"type":"text","text":"limit"}}]}},"error":"rate_limit","isApiErrorMessage":true,"uuid":"{uuid}","timestamp":"{}"}}"#, iso(at))
}

fn model_command(uuid: &str, at: i64) -> String {
    let rec = |u: String, content: &str| format!(r#"{{"parentUuid":"p","isSidechain":false,"type":"user","message":{{"role":"user","content":"{content}"}},"uuid":"{u}","timestamp":"{}"}}"#, iso(at));
    let away = format!(r#"{{"parentUuid":"p","isSidechain":false,"type":"system","subtype":"away_summary","content":"x","uuid":"{uuid}-s","timestamp":"{}"}}"#, iso(at));
    [rec(format!("{uuid}-c"), "<command-name>/model</command-name>"), rec(format!("{uuid}-o"), "<local-command-stdout>Set model</local-command-stdout>"), away].join("\n")
}

fn iso(at: i64) -> String {
    let (days, secs) = (at.div_euclid(86_400), at.rem_euclid(86_400));
    // civil date from days since 1970-01-01
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.000Z", secs / 3_600, secs / 60 % 60, secs % 60)
}

#[test]
fn the_newest_turn_record_is_a_prompt_or_a_reply() {
    let at = local(2026, 11, 9, 15, 0);
    let tail = [prompt("u1", at - 5), refused("a1", at - 4), model_command("m", at)].join("\n");
    assert_eq!(last_turn(&tail), Some(Turn { uuid: "a1".into(), at: at - 4 }), "the /model records are not a turn");
    assert_eq!(last_turn(&format!("{tail}\n{}\n", prompt("u2", at + 9))).map(|t| t.uuid), Some("u2".into()));
    let side = refused("a9", at + 9).replace(r#""isSidechain":false"#, r#""isSidechain":true"#);
    assert_eq!(last_turn(&format!("{tail}\n{side}")).map(|t| t.uuid), Some("a1".into()), "a subagent's");
    assert_eq!(last_turn(&model_command("m", at)), None);
}

/// A panel first seen an hour past its 3pm reset, read again the next
/// day with the same words: after a `/model` it is the old panel; after
/// a new prompt and its refusal it is a new one, read from that look,
/// also when the claude was never seen working in between.  The row
/// written survives a restart.
#[test]
fn a_panel_after_a_new_turn_is_first_seen_afresh() {
    let dir = scratch("turn");
    let file = dir.join(PANELS_FILE);
    let log = &mut log();
    let four = local(2026, 11, 9, 16, 0);
    let next_two = four + 22 * H;
    let screen = session_panel("3pm");
    let old = [prompt("u1", four - 2 * H), refused("a1", four - 2 * H + 1)].join("\n");
    let mut panels = kept(&file);
    assert_eq!(panels.shown(3, claude(1), true, None, four, || last_turn(&old), frame(1, &screen), log), None);
    panels.retain(|_| true, log);
    let mut panels = kept(&file);
    let commanded = format!("{old}\n{}", model_command("m", four + 20 * H));
    assert_eq!(panels.shown(3, claude(1), true, None, next_two, || last_turn(&commanded), frame(2, &screen), log), None, "/model is no turn");
    let again = format!("{commanded}\n{}\n{}", prompt("u2", next_two - 60), refused("a2", next_two - 59));
    let r = panels.shown(3, claude(1), true, None, next_two + 60, || last_turn(&again), frame(3, &screen), log);
    assert_eq!(r.map(|r| r.window), Some(Window::FiveHour), "refused again, an hour before the next 3pm");
    panels.retain(|_| true, log);
    let rows = decode(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(rows.get(&3).map(|r| r.first), Some(next_two + 60), "the panels file keeps the shape an older shell reads");
    let turns = decode_turns(&std::fs::read_to_string(dir.join(TURNS_FILE)).unwrap()).unwrap();
    assert_eq!(turns, vec![(3, "a2".to_string())]);
    let r = kept(&file).shown(3, claude(1), true, None, next_two + 120, || last_turn(&again), frame(4, &screen), log);
    assert_eq!(r.map(|r| r.window), Some(Window::FiveHour), "after a restart, the same turn: still the new panel");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A row from the shell before turns were kept, or one whose sighting
/// read no turn, takes only a turn from a later second as new; a turn
/// record older than the sighting (a resumed older transcript) is not.
#[test]
fn a_row_without_a_turn_takes_only_a_later_one() {
    let four = local(2026, 11, 9, 16, 0);
    let key = || (claude(1), Some("3pm".to_string()));
    let turn = |uuid: &str, at: i64| Some(Turn { uuid: uuid.into(), at });
    let mut first = FirstSeen::default();
    assert_eq!(first.first(3, key(), four, None), four);
    assert_eq!(first.first(3, key(), four + H, turn("a1", four)), four, "the same second as the sighting");
    assert_eq!(first.first(3, key(), four + 2 * H, turn("a0", four - H)), four, "an older transcript's");
    assert_eq!(first.first(3, key(), four + 3 * H, turn("a2", four + 2 * H)), four + 3 * H);
}

/// The panels file keeps the shape the shell before this one reads, so
/// a shell rolled back to it loses no row; the turns beside it load
/// onto the rows still there, and a turns file of another shape is
/// dropped without the rows.
#[test]
fn the_panels_file_keeps_its_shape_and_turns_load_beside_it() {
    let row = |first: i64, reset: Option<&str>| Row { key: (claude(1), reset.map(str::to_string)), first, turn: None };
    let v1 = decode("limit_panels\t1\n3\t1\t1\t100\t3pm\n4\t1\t1\t200\n").unwrap();
    assert_eq!((v1.get(&3), v1.get(&4)), (Some(&row(100, Some("3pm"))), Some(&row(200, None))));
    assert!(decode("limit_panels\t1\n3\t1\t1\n").is_none(), "a row short of its fixed fields");
    assert_eq!(decode_turns("limit_turns\t1\n3\ta1\n9\tb2\n"), Some(vec![(3, "a1".to_string()), (9, "b2".to_string())]));
    assert!(decode_turns("limit_turns\t1\n3\n").is_none() && decode_turns("limit_turns\t2\n").is_none());
    let dir = scratch("shape");
    std::fs::write(dir.join(PANELS_FILE), "limit_panels\t1\n3\t1\t1\t100\t3pm\n").unwrap();
    std::fs::write(dir.join(TURNS_FILE), "limit_turns\t1\n3\ta1\n9\tb2\n").unwrap();
    let mut first = FirstSeen::at(dir.join(PANELS_FILE));
    first.load();
    let four = local(2026, 11, 9, 16, 0);
    let key = || (claude(1), Some("3pm".to_string()));
    let turn = |uuid: &str, at: i64| Some(Turn { uuid: uuid.into(), at });
    assert_eq!(first.first(3, key(), four, turn("a1", 150)), 100, "the kept turn: the same panel");
    assert_eq!(first.first(3, key(), four, turn("a0", 50)), 100, "another record older than the sighting: a resumed transcript");
    std::fs::write(dir.join(TURNS_FILE), "garbage").unwrap();
    let mut first = FirstSeen::at(dir.join(PANELS_FILE));
    first.load();
    assert_eq!(first.first(3, key(), four, None), 100, "a bad turns file keeps the rows");
    std::fs::remove_dir_all(&dir).unwrap();
}
