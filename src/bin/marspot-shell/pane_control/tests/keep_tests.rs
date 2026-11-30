//! `pane.keep`: a pane put in `kept-panes.tsv` with its directory, name
//! and agent, shown as kept by `pane.list`, and taken out again.

use marspot_peer::control::{AgentKind, ErrorCode, KeepArgs};
use marspot_peer::json::Value;
use marspot_term::session_registry::{SessionEntry, write_session_entry};

use super::super::caller::{CallerKey, Peer};
use super::super::config::Config;
use super::super::conn::Conn;
use super::super::{ops_keep, ops_name, ops_read};
use super::{ctx, entry, hub_at, temp};

fn args(target: &str, off: bool, agent: Option<AgentKind>) -> KeepArgs {
    KeepArgs { flags: None, target: target.into(), off, agent, profile: None, model: if off { None } else { Some("gpt-5.5".into()) } }
}

fn kept_in_list(list: &Value, sid: u64) -> Option<bool> {
    let row = list.get("panes")?.arr().iter().find(|p| p.get("id").and_then(Value::i64) == Some(sid as i64))?;
    row.get("kept").and_then(Value::bool)
}

#[test]
fn pane_control_a_kept_pane_is_written_listed_and_taken_out() {
    let _sandbox = marspot_term::test_env::sandbox_state_dir();
    let (hub, _rx) = hub_at(&temp("keep"));
    let e = SessionEntry { pid: std::process::id() as i32, ..entry(5201, "/w/roles/finance") };
    write_session_entry(&e).unwrap();
    let c = ctx(CallerKey::Pane(5201), vec![e], Config::default());
    let mut conn = Conn::new(&hub, Peer::default(), None);

    let no_agent = ops_keep::keep(&mut conn, &c, &args("self", false, None)).unwrap_err();
    assert_eq!(no_agent.code, ErrorCode::BadRequest, "no agent runs there and none was named");

    ops_name::set(&mut conn, &c, "self", Some("finance")).unwrap();
    let before = ops_keep::changes();
    let v = ops_keep::keep(&mut conn, &c, &args("self", false, Some(AgentKind::Codex))).unwrap();
    assert!(ops_keep::changes() > before, "a keep is a change the keeper is woken for");
    assert_eq!((v.str_at("agent"), v.str_at("cwd")), (Some("codex"), Some("/w/roles/finance")));
    let rows = marspot_term::kept_panes::read();
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].name.as_deref(), rows[0].sid, rows[0].model.as_deref()), (Some("finance"), Some(5201), Some("gpt-5.5")));
    assert_eq!(kept_in_list(&ops_read::list(&conn, &c), 5201), Some(true));

    let before = ops_keep::changes();
    ops_keep::keep(&mut conn, &c, &args("5201", true, None)).unwrap();
    assert!(marspot_term::kept_panes::read().is_empty());
    assert!(ops_keep::changes() > before, "and so is taking it out");
    assert_eq!(kept_in_list(&ops_read::list(&conn, &c), 5201), Some(false));
    assert_eq!(ops_keep::keep(&mut conn, &c, &args("5201", true, None)).unwrap_err().code, ErrorCode::NoSuchPane);

    // a kept pane that is gone is taken out by the name it was kept under
    marspot_term::kept_panes::keep(marspot_term::kept_panes::Kept { sid: Some(999_999), ..rows[0].clone() }).unwrap();
    // (pane 5201 is in no window here, so the bare name reaches no pane)
    ops_keep::keep(&mut conn, &c, &args("finance", true, None)).unwrap();
    assert!(marspot_term::kept_panes::read().is_empty());
}

/// `flags` on pane.keep: the carried ones are kept for the pane and its
/// agent; a permission flag or codex's `-c` refuses the whole keep.
#[test]
fn pane_control_a_keep_takes_its_agent_s_flags_and_refuses_a_permission_flag() {
    use crate::plugins::handoff::{Agent, launch_flags};
    let _sandbox = marspot_term::test_env::sandbox_state_dir();
    let (hub, _rx) = hub_at(&temp("keep-flags"));
    let e = SessionEntry { pid: std::process::id() as i32, ..entry(5401, "/w/roles/cto") };
    write_session_entry(&e).unwrap();
    let c = ctx(CallerKey::Pane(5401), vec![e], Config::default());
    let mut conn = Conn::new(&hub, Peer::default(), None);
    let words = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
    let with = |agent, f: &str| KeepArgs { flags: Some(words(f)), ..args("self", false, Some(agent)) };
    for (agent, f) in [(AgentKind::Codex, "-c model_instructions_file=/p/x.md"), (AgentKind::Codex, "--add-dir /w -s danger-full-access"), (AgentKind::Claude, "--permission-mode bypassPermissions")] {
        let e = ops_keep::keep(&mut conn, &c, &KeepArgs { model: None, ..with(agent, f) }).unwrap_err();
        assert_eq!(e.code, ErrorCode::BadRequest, "{f}");
    }
    assert!(marspot_term::kept_panes::read().is_empty(), "refused before it is kept");
    let v = ops_keep::keep(&mut conn, &c, &KeepArgs { model: None, ..with(AgentKind::Claude, "--append-system-prompt-file /p/cto.md --add-dir /w/a /w/b") }).unwrap();
    let shown: Vec<&str> = v.get("flags").unwrap().arr().iter().filter_map(Value::str).collect();
    assert_eq!(shown, ["--append-system-prompt-file", "/p/cto.md", "--add-dir", "/w/a", "--add-dir", "/w/b"]);
    assert_eq!(launch_flags::of(5401, Agent::Claude), words("--append-system-prompt-file /p/cto.md --add-dir /w/a --add-dir /w/b"));
    assert!(launch_flags::of(5401, Agent::Codex).is_empty());
    // the MCP config marspot adds to every claude it starts is its own
    let own = _sandbox.path().join("claude-mcp.json").display().to_string();
    let v = ops_keep::keep(&mut conn, &c, &KeepArgs { model: None, ..with(AgentKind::Claude, &format!("--mcp-config {own} --add-dir /w/c")) }).unwrap();
    let shown: Vec<&str> = v.get("flags").unwrap().arr().iter().filter_map(Value::str).collect();
    assert_eq!(shown, ["--add-dir", "/w/c"]);
    assert_eq!(launch_flags::of(5401, Agent::Claude), words("--add-dir /w/c"));
}

/// Before the file of flags is loaded, a keep without flags says the
/// pane's flags are not known, not that it has none.
#[test]
fn pane_control_a_keep_before_the_flags_are_loaded_says_they_are_unknown() {
    use crate::plugins::handoff::{Agent, launch_flags};
    let _sandbox = marspot_term::test_env::sandbox_state_dir();
    let (hub, _rx) = hub_at(&temp("keep-unknown"));
    let e = SessionEntry { pid: std::process::id() as i32, ..entry(5501, "/w/roles/coo") };
    write_session_entry(&e).unwrap();
    let c = ctx(CallerKey::Pane(5501), vec![e], Config::default());
    let mut conn = Conn::new(&hub, Peer::default(), None);
    let v = ops_keep::keep(&mut conn, &c, &KeepArgs { model: None, ..args("self", false, Some(AgentKind::Claude)) }).unwrap();
    assert!(matches!(v.get("flags"), Some(Value::Null)), "{:?}", v.get("flags"));
    assert!(launch_flags::of(5501, Agent::Claude).is_empty(), "loaded now");
    let v = ops_keep::keep(&mut conn, &c, &KeepArgs { model: None, ..args("self", true, None) }).unwrap();
    assert_eq!(v.get("kept").and_then(Value::bool), Some(false));
    let v = ops_keep::keep(&mut conn, &c, &KeepArgs { model: None, ..args("self", false, Some(AgentKind::Claude)) }).unwrap();
    assert!(v.get("flags").unwrap().arr().is_empty(), "known to be none");
}

#[test]
fn pane_control_a_name_kept_for_one_pane_is_refused_for_another_and_a_close_asked_for_unkeeps() {
    let _sandbox = marspot_term::test_env::sandbox_state_dir();
    let (hub, _rx) = hub_at(&temp("keep-clash"));
    let me = std::process::id() as i32;
    let (a, b) = (SessionEntry { pid: me, ..entry(5301, "/w/a") }, SessionEntry { pid: me, ..entry(5302, "/w/b") });
    write_session_entry(&a).unwrap();
    write_session_entry(&b).unwrap();
    let c = ctx(CallerKey::Pane(5301), vec![a, b], Config::default());
    let mut conn = Conn::new(&hub, Peer::default(), None);
    ops_name::set(&mut conn, &c, "5301", Some("cfo")).unwrap();
    ops_name::set(&mut conn, &c, "5302", Some("cfo")).unwrap();
    ops_keep::keep(&mut conn, &c, &args("5301", false, Some(AgentKind::Codex))).unwrap();
    let clash = ops_keep::keep(&mut conn, &c, &args("5302", false, Some(AgentKind::Codex))).unwrap_err();
    assert_eq!(clash.code, ErrorCode::BadRequest);
    assert!(clash.message.contains("pane 5301") && clash.message.contains("cfo"), "{}", clash.message);
    let rows = marspot_term::kept_panes::read();
    assert_eq!(rows.iter().map(|r| r.sid).collect::<Vec<_>>(), vec![Some(5301)], "the first stays kept");
    // pane.close of a kept pane, once the core closed it
    ops_keep::closed(5301);
    assert!(marspot_term::kept_panes::read().is_empty());
    ops_keep::closed(5301);
}
