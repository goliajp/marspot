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
    let h = |id: &str, acct: &str, start: i64, stop: i64| Helper { id: id.into(), accts: vec![(start, acct.into())], start, stop: Some(stop) };
    assert_eq!(hs, [h("7", "P5", T, T + 900), h("9", "P3", T + 50, T + 2000)]);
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
    assert_eq!(f.sessions, [(0, "s-named".to_string()), (1, "s-late".to_string())]);
    assert_eq!((f.by_bound, f.by_time), (1, 1));
    assert_eq!(f.unclaimed, (1, 1.5), "a session running past every helper's stop is no helper's");
}

#[test]
fn a_helpers_cells_come_from_its_records_in_place_of_the_log() {
    let mut cells = Cells::new();
    cells.insert(("claude".into(), "7".into(), "P5".into(), "other".into(), T), [4.0, 0.0, 0.0]);
    cells.insert(("claude".into(), "3".into(), "P1".into(), "other".into(), T), [2.0, 0.0, 0.0]);
    let replies: Replies = [("s".to_string(), vec![reply(T + 10, 1), reply(T + 20, 2), reply(T + 400, 3)])].into_iter().collect();
    let hs = [Helper { id: "7".into(), accts: vec![(T, "P5".into())], start: T, stop: None }];
    let mut found = Found { sessions: vec![(0, "s".into())], ..Found::default() };
    replace(&mut cells, &mut found, &hs, &replies, |_, t| (t.output as f64, false));
    let got: Vec<_> = cells.iter().map(|((_, sid, acct, _, cell), v)| (sid.as_str(), acct.as_str(), *cell - T, v[0])).collect();
    assert_eq!(got, [("3", "P1", 0, 2.0), ("7", "P5", 0, 3.0), ("7", "P5", 300, 3.0)]);
    assert_eq!((found.log_pts, found.records_pts), (4.0, 6.0));
}

#[test]
fn a_moved_helpers_replies_go_on_the_account_it_was_on_when_each_came() {
    let lines = [
        format!("{}\t{}\t7\tstarted\tparent=1\tagent=claude\taccount=P5\tmodel=m", ms(T), ms(T)),
        format!("{}\t{}\t7\tconversation_changed\tconv=parent-conv", ms(T + 100), ms(T + 100)),
        format!("{}\t{}\t7\taccount_changed\taccount=P2", ms(T + 600), ms(T + 600)),
        format!("{}\t{}\t8\taccount_changed\taccount=P9", ms(T + 700), ms(T + 700)),
        format!("{}\t{}\t7\taccount_changed\taccount=P4", ms(T + 1200), ms(T + 1200)),
        format!("{}\t{}\t7\tstopped", ms(T + 2000), ms(T + 2000)),
        format!("{}\t{}\t7\taccount_changed\taccount=P1", ms(T + 2100), ms(T + 2100)),
    ]
    .join("\n");
    let mut hs = Vec::new();
    helpers(&lines, T, &mut hs);
    assert_eq!(hs.len(), 1);
    assert_eq!(hs[0].accts, [(T, "P5".to_string()), (T + 600, "P2".to_string()), (T + 1200, "P4".to_string())], "a change after its stop or of another sid is not its own");
    assert_eq!((hs[0].acct_at(T - 5), hs[0].acct_at(T + 599), hs[0].acct_at(T + 600), hs[0].acct_at(T + 1900)), ("P5", "P5", "P2", "P4"));

    // its session found by time; the parent's conversation named by
    // conversation_changed is not taken as the helper's
    let replies: Replies = [
        ("s".to_string(), vec![reply(T + 30, 1), reply(T + 590, 2), reply(T + 610, 4), reply(T + 1500, 8)]),
        ("parent-conv".to_string(), vec![reply(T + 5000, 16)]),
    ]
    .into_iter()
    .collect();
    let mut found = find(&hs, &BTreeSet::new(), &replies, |_| 0.0);
    assert_eq!(found.sessions, [(0, "s".to_string())]);
    let mut cells = Cells::new();
    replace(&mut cells, &mut found, &hs, &replies, |_, t| (t.output as f64, false));
    let mut by_acct = std::collections::BTreeMap::<&str, f64>::new();
    for ((_, sid, acct, ..), v) in &cells {
        assert_eq!(sid, "7");
        *by_acct.entry(acct.as_str()).or_default() += v[0];
    }
    assert_eq!(by_acct.into_iter().collect::<Vec<_>>(), [("P2", 4.0), ("P4", 8.0), ("P5", 3.0)]);
    assert_eq!(found.records_pts, 15.0);
}
