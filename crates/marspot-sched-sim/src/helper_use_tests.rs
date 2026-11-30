use std::collections::BTreeSet;

use marspot_agent::types::{ModelId, Tokens};

use super::*;
use crate::events::Cells;
use crate::panes::Replies;

const T: i64 = 1_795_741_200;

fn ms(t: i64) -> String {
    (t * 1000).to_string()
}

fn log() -> String {
    [
        format!("{}\t{}\t7\tstarted\tparent=1\tagent=claude\taccount=P5\tmodel=m\ttask=x", ms(T), ms(T)),
        format!("{}\t{}\t8\tstarted\tparent=1\tagent=codex\taccount=P1\tmodel=m", ms(T), ms(T)),
        format!("{}\t{}\t9\tstarted\tparent=1\tagent=claude\taccount=P3\tmodel=m", ms(T + 50), ms(T + 50)),
        format!("{}\t{}\t7\tstopped", ms(T + 900), ms(T + 900)),
        format!("{}\t{}\t9\tstopped", ms(T + 2000), ms(T + 2000)),
    ]
    .join("\n")
}

fn reply(at: i64, out: u64) -> (i64, ModelId, Tokens) {
    (at, ModelId::new("claude-opus-5-5"), Tokens { output: out, ..Tokens::default() })
}

#[test]
fn helpers_of_claude_are_read_with_their_account_and_life() {
    let mut hs = Vec::new();
    helpers(&log(), T, &mut hs);
    assert_eq!(hs, [Helper { id: "7".into(), acct: "P5".into(), start: T, stop: Some(T + 900) }, Helper { id: "9".into(), acct: "P3".into(), start: T + 50, stop: Some(T + 2000) }]);
    let mut late = Vec::new();
    helpers(&log(), T + 1, &mut late);
    assert_eq!(late.len(), 1, "a helper started before the trace is not one of it");
}

#[test]
fn a_helpers_session_is_the_one_its_line_names_else_the_one_inside_its_life() {
    let mut hs = Vec::new();
    helpers(&log(), T, &mut hs);
    let replies: Replies = [
        ("s-named".to_string(), vec![reply(T + 100, 10)]),
        ("s-pane".to_string(), vec![reply(T + 60, 10)]),
        ("s-late".to_string(), vec![reply(T + 120, 10), reply(T + 1900, 10)]),
        ("s-after".to_string(), vec![reply(T + 120, 10), reply(T + 2500, 10)]),
    ]
    .into_iter()
    .collect();
    let bound: BTreeSet<(String, String)> = [("7".to_string(), "s-named".to_string()), ("3".to_string(), "s-pane".to_string())].into_iter().collect();
    let f = find(&hs, &bound, &replies, |_| 1.5);
    assert_eq!(f.sessions, [("7".to_string(), "P5".to_string(), "s-named".to_string()), ("9".to_string(), "P3".to_string(), "s-late".to_string())]);
    assert_eq!((f.by_bound, f.by_time), (1, 1));
    assert_eq!(f.unclaimed, (1, 1.5), "a session running past every helper's stop is no helper's");
}

#[test]
fn a_helpers_cells_come_from_its_records_in_place_of_the_log() {
    let mut cells = Cells::new();
    cells.insert(("claude".into(), "7".into(), "P5".into(), "other".into(), T), [4.0, 0.0, 0.0]);
    cells.insert(("claude".into(), "3".into(), "P1".into(), "other".into(), T), [2.0, 0.0, 0.0]);
    let replies: Replies = [("s".to_string(), vec![reply(T + 10, 1), reply(T + 20, 2), reply(T + 400, 3)])].into_iter().collect();
    let mut found = Found { sessions: vec![("7".into(), "P5".into(), "s".into())], ..Found::default() };
    replace(&mut cells, &mut found, &replies, |_, t| (t.output as f64, false));
    let got: Vec<_> = cells.iter().map(|((_, sid, acct, _, cell), v)| (sid.as_str(), acct.as_str(), *cell - T, v[0])).collect();
    assert_eq!(got, [("3", "P1", 0, 2.0), ("7", "P5", 0, 3.0), ("7", "P5", 300, 3.0)]);
    assert_eq!((found.log_pts, found.records_pts), (4.0, 6.0));
}
