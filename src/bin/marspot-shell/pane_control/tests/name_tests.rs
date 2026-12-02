//! `pane.name`: a pane named over the socket answers to that name, two
//! panes of one name are both told apart by code, and the name is kept
//! in the file a restarted shell reads.

use marspot_peer::control::ErrorCode;
use marspot_peer::json::Value;
use marspot_term::session_registry::{SessionEntry, write_session_entry};

use super::super::caller::{CallerKey, Peer};
use super::super::config::Config;
use super::super::conn::Conn;
use super::super::{dispatch, names, ops_name, ops_read};
use super::{ctx, entry, hub_at, temp};

fn live(sid: u64, cwd: &str) -> SessionEntry {
    let e = SessionEntry { pid: std::process::id() as i32, ..entry(sid, cwd) };
    write_session_entry(&e).unwrap();
    e
}

fn listed_name(list: &Value, sid: u64) -> Option<String> {
    let row = list.get("panes")?.arr().iter().find(|p| p.get("id").and_then(Value::i64) == Some(sid as i64))?;
    row.str_at("name").map(String::from)
}

#[test]
fn pane_control_a_named_pane_answers_to_its_name_and_keeps_it() {
    let _sandbox = marspot_term::test_env::sandbox_state_dir();
    let (hub, _rx) = hub_at(&temp("name"));
    // both in a window: a shadow pane answers only to its full name
    let panes = [5101, 5102].map(|sid| marspot::state::SavedPane { sid, ..Default::default() }).to_vec();
    let win = marspot::state::SavedWindowLayout { key: 0, grid_cols: 2, grid_rows: 1, focused_idx: 0, panes };
    marspot::state::write(&marspot::state::SavedState { windows: vec![win], key_window: 0 }).unwrap();
    let (a, b) = (live(5101, "/w/roles/cto"), live(5102, "/w/marspot"));
    let c = ctx(CallerKey::Pane(5101), vec![a, b], Config::default());
    let mut conn = Conn::new(&hub, Peer::default(), None);
    let code = marspot_term::pane_code::code_for(5101).unwrap();

    let v = ops_name::set(&mut conn, &c, "self", Some("chief")).unwrap();
    assert_eq!(v.str_at("was"), Some(format!("cto#{code}").as_str()));
    assert_eq!(v.str_at("name"), Some(format!("chief#{code}").as_str()));
    assert_eq!(v.str_at("shown"), Some("chief"), "no other pane is called chief");
    assert_eq!(names::resolve_coded("chief", &c.obs).unwrap(), 5101);
    assert_eq!(names::resolve_coded(&format!("chief#{code}"), &c.obs).unwrap(), 5101);
    assert_eq!(names::resolve_coded("cto", &c.obs).unwrap_err().code, ErrorCode::NoSuchPane);
    assert_eq!(listed_name(&ops_read::list(&conn, &c), 5101), Some(format!("chief#{code}")));

    // a second pane given the same name: both are shown with their codes
    ops_name::set(&mut conn, &c, "5102", Some("chief")).unwrap();
    let e = names::resolve_coded("chief", &c.obs).unwrap_err();
    assert_eq!(e.code, ErrorCode::AmbiguousPane);
    assert_eq!(e.candidates.len(), 2, "{e:?}");
    let shown = marspot::pane_name::assign(&names::pane_refs_in(&c.obs));
    assert!(shown.iter().all(|(_, n)| n.starts_with("chief#")), "{shown:?}");

    // what a restarted shell reads
    let file = std::fs::read_to_string(marspot_term::paths::state_root().join("pane-names")).unwrap();
    assert_eq!(file, "5101\tchief\n5102\tchief\n");

    ops_name::set(&mut conn, &c, "5102", None).unwrap();
    assert_eq!(names::resolve_coded("chief", &c.obs).unwrap(), 5101);
    assert_eq!(names::resolve_coded("marspot", &c.obs).unwrap(), 5102, "named by its directory again");
    assert_eq!(ops_name::set(&mut conn, &c, "nobody-here", Some("x")).unwrap_err().code, ErrorCode::NoSuchPane);
}

/// A bare name reaches the one pane given it, a shadow pane too, and one
/// opened after the observation; two panes of that name are ambiguous,
/// with both offered.
#[test]
fn pane_control_a_bare_name_reaches_its_one_pane_and_two_are_ambiguous() {
    let _sandbox = marspot_term::test_env::sandbox_state_dir();
    let (hub, _rx) = hub_at(&temp("bare-name"));
    // 5601 is in a window; 5602 is in none (a shadow pane)
    let panes = vec![marspot::state::SavedPane { sid: 5601, ..Default::default() }];
    let win = marspot::state::SavedWindowLayout { key: 0, grid_cols: 1, grid_rows: 1, focused_idx: 0, panes };
    marspot::state::write(&marspot::state::SavedState { windows: vec![win], key_window: 0 }).unwrap();
    let (a, b) = (live(5601, "/w/top"), live(5602, "/w/top"));
    let c = ctx(CallerKey::Pane(5601), vec![a, b], Config::default());
    let mut conn = Conn::new(&hub, Peer::default(), None);
    assert_eq!(names::resolve_coded("top", &c.obs).unwrap(), 5601, "an unnamed shadow pane answers only to its full name");
    ops_name::set(&mut conn, &c, "5602", Some("zed-test")).unwrap();
    assert_eq!(names::resolve_coded("zed-test", &c.obs).unwrap(), 5602, "a shadow pane named of its own answers to the name");
    assert_eq!(dispatch::target(&c, "zed-test").unwrap(), 5602);

    // a pane opened a moment ago, not in the observation yet
    live(5603, "/w/late");
    ops_name::set(&mut conn, &c, "5603", Some("late-one")).unwrap();
    assert_eq!(dispatch::target(&c, "late-one").unwrap(), 5603);

    ops_name::set(&mut conn, &c, "5601", Some("zed-test")).unwrap();
    let e = dispatch::target(&c, "zed-test").unwrap_err();
    assert_eq!(e.code, ErrorCode::AmbiguousPane, "{e:?}");
    assert_eq!(e.candidates.len(), 2, "{e:?}");
    ops_name::set(&mut conn, &c, "5601", None).unwrap();
    ops_name::set(&mut conn, &c, "5603", Some("zed-test")).unwrap();
    let e = dispatch::target(&c, "zed-test").unwrap_err();
    assert_eq!(e.code, ErrorCode::AmbiguousPane, "one listed and one too new to be: still two");
    assert_eq!(dispatch::target(&c, "no-such-name").unwrap_err().code, ErrorCode::NoSuchPane);
}
