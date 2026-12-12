//! `pane.keep`: a pane put in `kept-panes.tsv` with its directory, name
//! and agent, shown as kept by `pane.list`, and taken out again.

use marspot_peer::control::{AgentKind, ErrorCode, KeepArgs};
use marspot_peer::json::Value;
use marspot_term::session_registry::{SessionEntry, write_session_entry};

use super::super::caller::{CallerKey, Peer};
use super::super::config::Config;
use super::super::conn::Conn;
use marspot_term::kept_panes::{Extra, Kept};

use super::super::{ops_keep, ops_name, ops_pane, ops_read};
use super::{ctx, entry, hub_at, temp};

fn args(target: &str, off: bool, agent: Option<AgentKind>) -> KeepArgs {
    KeepArgs { flags: None, target: target.into(), off, agent, profile: None, model: if off { None } else { Some(Some("gpt-5.5".into())) }, trust_dir: None }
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

/// Keeping a pane again changes only what is given: a model not given
/// stays, `none` clears it.  The row has the pane's code, where it is
/// shown, the opt-in, and follows a new name.
#[test]
fn pane_control_a_keep_again_merges_and_the_row_carries_the_pane_s_identity() {
    let _sandbox = marspot_term::test_env::sandbox_state_dir();
    let (hub, _rx) = hub_at(&temp("keep-merge"));
    let me = std::process::id() as i32;
    let (top, kept) = (SessionEntry { pid: me, ..entry(5701, "/w/top") }, SessionEntry { pid: me, shadow_of: 5701, ..entry(5702, "/w/cfo") });
    write_session_entry(&top).unwrap();
    write_session_entry(&kept).unwrap();
    let c = ctx(CallerKey::Pane(5701), vec![top, kept], Config::default());
    let mut conn = Conn::new(&hub, Peer::default(), None);
    ops_name::set(&mut conn, &c, "5702", Some("cfo")).unwrap();
    ops_keep::keep(&mut conn, &c, &KeepArgs { trust_dir: Some(true), ..args("5702", false, Some(AgentKind::Claude)) }).unwrap();
    let row = marspot_term::kept_panes::read().remove(0);
    let code = marspot_term::pane_code::code_for(5702).unwrap();
    assert_eq!(row.model.as_deref(), Some("gpt-5.5"));
    assert_eq!(row.extra, Extra { code: Some(code), shadow: true, parent: Some(5701), trust_dir: true, starter: Some(5701) });

    // again with nothing but the agent: the model and the opt-in stay
    let again = KeepArgs { model: None, ..args("5702", false, Some(AgentKind::Claude)) };
    ops_keep::keep(&mut conn, &c, &again).unwrap();
    let row = marspot_term::kept_panes::read().remove(0);
    assert_eq!((row.model.as_deref(), row.extra.trust_dir), (Some("gpt-5.5"), true), "a keep without --model kept its model");
    ops_keep::keep(&mut conn, &c, &KeepArgs { model: Some(None), trust_dir: Some(false), ..again }).unwrap();
    let row = marspot_term::kept_panes::read().remove(0);
    assert_eq!((row.model, row.extra.trust_dir), (None, false), "cleared when asked");

    ops_name::set(&mut conn, &c, "5702", Some("finance")).unwrap();
    assert_eq!(marspot_term::kept_panes::read()[0].name.as_deref(), Some("finance"), "a new name is the one it is opened again under");
}

/// A kept pane opened again goes back under its parent while that runs,
/// as a top pane once it is gone.
#[test]
fn pane_control_a_kept_pane_is_opened_again_where_it_was() {
    let mut k = Kept { name: Some("cfo".into()), cwd: "/w/cfo".into(), agent: "claude".into(), profile: None, model: None, sid: Some(70), extra: Extra::default() };
    k.extra = Extra { code: Some(4242), shadow: true, parent: Some(5), ..Extra::default() };
    let a = ops_keep::open_args(&k, |s| s == 5);
    assert_eq!((a.shadow, a.parent.as_deref(), a.name.as_deref(), a.cwd.as_deref()), (true, Some("5"), Some("cfo"), Some("/w/cfo")));
    let a = ops_keep::open_args(&k, |_| false);
    assert_eq!((a.shadow, a.parent), (false, None), "its parent is gone");
    k.extra.shadow = false;
    assert!(!ops_keep::open_args(&k, |_| true).shadow, "a pane that was in a window goes back to one");
}

/// The pane opened again for a kept pane that is gone takes back its
/// code and its name.
#[test]
fn pane_control_a_kept_pane_opened_again_takes_back_its_code_and_name() {
    use marspot::shell_proto::{CAP_SHADOWS, MsgType, PaneSpawned, encode_pane_spawned};
    let _sandbox = marspot_term::test_env::sandbox_state_dir();
    // pane 70 had 4242 and is gone; 71 had 1111 and its session process is not running
    std::fs::write(marspot_term::paths::state_root().join("pane-codes"), "70\t4242\n71\t1111\n").unwrap();
    let (hub, rx) = hub_at(&temp("keep-code"));
    hub.caps.store(CAP_SHADOWS, std::sync::atomic::Ordering::Release);
    let c = ctx(CallerKey::External, Vec::new(), Config::default());
    let mut rx = Some(rx);
    let mut open = |want: u16, sid: u64| {
        let h = &hub;
        let r = rx.take().unwrap();
        let (v, r) = std::thread::scope(|s| {
            let core = s.spawn(move || {
                let Ok(super::super::MainCmd::Send { msg: MsgType::PaneSpawn, payload, .. }) = r.recv_timeout(std::time::Duration::from_secs(5)) else { panic!("no spawn") };
                let m = marspot::shell_proto::decode_pane_spawn(&payload).unwrap();
                let s = PaneSpawned { req_id: m.req_id, ok: true, sid, err: String::new(), window_id: 0 };
                h.links.route(MsgType::PaneSpawned, &encode_pane_spawned(&s).unwrap());
                r
            });
            let mut conn = Conn::new(h, Peer::default(), None);
            let k = Kept { name: Some("cfo".into()), cwd: "/w/cfo".into(), agent: "claude".into(), profile: None, model: None, sid: Some(70), extra: Extra { code: Some(want), ..Extra::default() } };
            let v = ops_pane::open_kept(&mut conn, &c, &ops_keep::open_args(&k, |_| false), Some(want)).unwrap();
            (v, core.join().unwrap())
        });
        rx = Some(r);
        v
    };
    let v = open(4242, 77);
    assert_eq!(marspot_term::pane_code::code_for(77).unwrap(), 4242);
    assert_eq!(v.str_at("name"), Some("cfo#4242"), "{v:?}");
    assert_eq!(marspot_term::pane_names::name_of(77).as_deref(), Some("cfo"));
    // pane 71 is not running: its code is free for a pane opened again
    open(1111, 78);
    assert_eq!(marspot_term::pane_code::code_for(78).unwrap(), 1111);
}

/// A keep that names an account nobody is logged in to is refused with
/// what to do, the pane is not kept; once the login is written the same
/// keep is taken, without a restart.
#[test]
fn pane_control_a_keep_on_an_account_without_a_login_says_to_log_in_first() {
    let home = marspot_term::test_env::TempDir::new("keep-login");
    let mut sandbox = marspot_term::test_env::sandbox_state_dir();
    sandbox.env.set("HOME", home.path());
    let ten = home.join(".codex-profile-10");
    std::fs::create_dir_all(&ten).unwrap();
    let (hub, _rx) = hub_at(&temp("keep-login"));
    let e = SessionEntry { pid: std::process::id() as i32, ..entry(5501, "/w/roles/coo") };
    write_session_entry(&e).unwrap();
    let c = ctx(CallerKey::Pane(5501), vec![e], Config::default());
    let mut conn = Conn::new(&hub, Peer::default(), None);
    let on = |n: u8| KeepArgs { profile: Some(Some(n)), ..args("self", false, Some(AgentKind::Codex)) };

    let no = ops_keep::keep(&mut conn, &c, &on(10)).unwrap_err();
    assert_eq!(no.code, ErrorCode::NoAccount);
    assert!(no.message.contains("P10 is not logged in") && no.message.contains("log in first"), "{}", no.message);
    assert!(no.message.contains(&format!("CODEX_HOME={} codex login", ten.display())), "{}", no.message);
    assert!(marspot_term::kept_panes::read().is_empty(), "refused before it is kept");
    let none = ops_keep::keep(&mut conn, &c, &on(11)).unwrap_err();
    assert!(none.message.contains("no account P11"), "{}", none.message);

    // a codex login as codex writes it
    std::fs::write(ten.join("auth.json"), r#"{"tokens":{"refresh_token":"none","account_id":"ten"}}"#).unwrap();
    let v = ops_keep::keep(&mut conn, &c, &on(10)).unwrap();
    assert_eq!(v.get("profile").and_then(Value::i64), Some(10));
}
