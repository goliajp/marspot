use super::*;
use marspot_json::parse;

fn list(text: &str) -> Value {
    parse(text).unwrap()
}

const TWO: &str = r#"[
  {"id":7,"name":"proj","cwd":"/w/proj","shadow":false,"parent":null,"cell":"w(1,1,1)","agent":"claude","state":"busy:tool_awaiting_approval","dormant":false,"session":"abc"},
  {"id":9,"name":"sh","cwd":"/w/sh","shadow":true,"parent":7,"cell":null,"agent":null,"state":"awaiting_user","dormant":false,"session":null}
]"#;

#[test]
fn rows_read_the_shells_pane_list() {
    let v = list(TWO);
    let a = pane_row(&v.arr()[0], 0).unwrap();
    assert_eq!((a.id, a.window, a.parent, a.kind, a.agent, a.state), (7, 1, None, PaneKind::Agent, 1, PaneState::AwaitingApproval));
    assert_eq!((a.name.as_str(), a.title.as_str(), a.session.as_str()), ("proj", "proj", "abc"));
    let b = pane_row(&v.arr()[1], 1).unwrap();
    assert_eq!((b.kind, b.parent, b.state, b.order, b.window), (PaneKind::Shadow, Some(7), PaneState::Idle, 1, 0));
    assert!(pane_row(&parse(r#"{"name":"x"}"#).unwrap(), 0).is_none(), "a row without an id");
    let dormant = parse(r#"{"id":3,"state":"busy:working","dormant":true}"#).unwrap();
    assert_eq!(pane_row(&dormant, 0).unwrap().state, PaneState::Dormant);
}

#[test]
fn rows_number_changes_and_answer_cursors() {
    let mut t = Panes::new(5);
    let (changed, gone) = t.update(&list(TWO));
    assert_eq!((changed.len(), gone.len()), (2, 0));
    let c = t.cursor();
    assert_eq!(t.update(&list(TWO)), (vec![], vec![]), "the same list changes nothing");
    let moved = TWO.replace("busy:tool_awaiting_approval", "awaiting_user");
    let (changed, _) = t.update(&list(&moved));
    assert_eq!(changed.iter().map(|r| r.id).collect::<Vec<_>>(), vec![7]);
    let one = format!("[{}]", list(&moved).arr()[0].to_json());
    let (_, gone) = t.update(&list(&one));
    assert_eq!(gone, vec![9]);
    let (rows, gone) = t.since(c).unwrap();
    assert_eq!((rows.iter().map(|r| r.id).collect::<Vec<_>>(), gone), (vec![7], vec![9]));
    assert!(t.since(Cursor { epoch: 4, rev: c.rev }).is_none(), "another epoch");
    assert!(t.since(Cursor { epoch: 5, rev: 999 }).is_none(), "a cursor from the future");
}

#[test]
fn convo_messages_keep_all_64_bits() {
    let v = parse(r#"{"seq":"18446744073709551615","role":"tool_call","at":5,"text":"ls","tool":"Bash","call_id":"t1","status":"failed","truncated":true,"full_len":9}"#).unwrap();
    let m = convo_msg(&v);
    assert_eq!((m.seq, m.role, m.status, m.truncated, m.full_len), (u64::MAX, Role::ToolCall, Some(CallStatus::Failed), true, 9));
}
