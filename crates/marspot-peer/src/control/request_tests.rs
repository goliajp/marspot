use super::*;

fn code_of(line: &str) -> ErrorCode {
    parse(line).unwrap_err().code
}

#[test]
fn pane_control_unknown_keys_are_ignored() {
    let r = parse(r#"{"v":7,"op":"pane.read","later":{"x":1},"caller":{"thread":"t1","who":2},"args":{"target":"spg","new_arg":true}}"#)
        .unwrap();
    assert_eq!(r.caller_thread.as_deref(), Some("t1"));
    let Op::Read(a) = r.op else { panic!() };
    assert_eq!((a.target.as_str(), a.history_lines, a.timeout_s, a.wait, a.since), ("spg", 0, 60, None, None));
}

#[test]
fn pane_control_missing_required_is_bad_request() {
    for line in [
        r#"{}"#,
        r#"[1]"#,
        r#"not json"#,
        r#"{"op":"pane.send","args":{"text":"x"}}"#,
        r#"{"op":"pane.send","args":{"target":"a"}}"#,
        r#"{"op":"pane.send","args":{"target":"a","text":"x","keys":["enter"]}}"#,
        r#"{"op":"pane.run","args":{"target":"a"}}"#,
        r#"{"op":"pane.resize","args":{"target":"a","cols":80}}"#,
        r#"{"op":"pane.place","args":{"target":"a","where":"moon"}}"#,
        r#"{"op":"pane.read","args":{"target":"a","wait":{"quiet_ms":5}}}"#,
        r#"{"op":"pane.read","args":{"target":"a","wait":{"nothing":true}}}"#,
        r#"{"op":"pane.send","args":{"target":"a","keys":["hyper"]}}"#,
        r#"{"op":"pane.send","args":{"target":"a","bytes_b64":"!!"}}"#,
        r#"{"op":"pane.fly"}"#,
    ] {
        assert_eq!(code_of(line), ErrorCode::BadRequest, "{line}");
    }
}

#[test]
fn pane_control_send_over_32k_is_limit_bytes() {
    let big = "x".repeat(32 * 1024 + 1);
    let line = format!(r#"{{"op":"pane.send","args":{{"target":"a","text":"{big}"}}}}"#);
    assert_eq!(code_of(&line), ErrorCode::LimitBytes);
    let run = format!(r#"{{"op":"pane.run","args":{{"target":"a","command":"{big}"}}}}"#);
    assert_eq!(code_of(&run), ErrorCode::LimitBytes);
    let fits = "x".repeat(32 * 1024);
    let run = format!(r#"{{"op":"pane.run","args":{{"target":"a","command":"{fits}"}}}}"#);
    assert!(parse(&run).is_ok());
}

#[test]
fn pane_control_limits_are_clamped() {
    let r = parse(r#"{"op":"pane.read","args":{"target":5,"history_lines":99999,"timeout_s":99999}}"#).unwrap();
    let Op::Read(a) = r.op else { panic!() };
    assert_eq!((a.target.as_str(), a.history_lines, a.timeout_s), ("5", 2000, 3600));
}

#[test]
fn pane_control_a_pane_name_is_checked_where_it_comes_in() {
    let r = parse(r#"{"op":"pane.name","args":{"target":"spg","name":"cto"}}"#).unwrap();
    assert_eq!(r.op, Op::Name { target: "spg".into(), name: Some("cto".into()) });
    assert!(!r.op.is_read_only() && r.op.name() == "pane.name");
    let cleared = parse(r#"{"op":"pane.name","args":{"target":"spg","name":""}}"#).unwrap();
    assert_eq!(cleared.op, Op::Name { target: "spg".into(), name: None });
    for bad in [r#"{"op":"pane.name","args":{"target":"spg"}}"#, r#"{"op":"pane.name","args":{"target":"spg","name":"codex"}}"#, r#"{"op":"pane.name","args":{"target":"spg","name":"a b"}}"#] {
        assert_eq!(code_of(bad), ErrorCode::BadRequest, "{bad}");
    }
    assert_eq!(code_of(r#"{"op":"pane.open","args":{"name":"99"}}"#), ErrorCode::BadRequest);
    let Op::Open(o) = parse(r#"{"op":"pane.open","args":{"name":"cto"}}"#).unwrap().op else { panic!() };
    assert_eq!(o.name.as_deref(), Some("cto"));
}

#[test]
fn pane_control_every_request_round_trips() {
    let reqs = [
        Op::List,
        Op::Open(OpenArgs { cwd: Some("/w".into()), shadow: false, new_window: false, parent: Some("self".into()), cols: 90, rows: 30, command: Some("ls".into()), name: None, agent: None, flags: Vec::new(), trust_dir: false }),
        Op::Open(OpenArgs { cwd: None, shadow: false, new_window: true, parent: None, cols: 120, rows: 40, command: None, name: None, agent: None, flags: Vec::new(), trust_dir: false }),
        Op::Open(OpenArgs { cwd: None, shadow: true, new_window: false, parent: None, cols: 120, rows: 40, command: Some("claude".into()), name: None, agent: Some(AgentKind::Claude), flags: vec!["--add-dir".into(), "/w b".into()], trust_dir: true }),
        Op::Send(SendArgs { target: "spg#1".into(), input: Input::Text { text: "a\nb".into(), enter: false }, force: true }),
        Op::Send(SendArgs { target: "1".into(), input: Input::Keys(vec!["ctrl-c".into(), "up".into()]), force: false }),
        Op::Send(SendArgs { target: "1".into(), input: Input::Bytes(vec![0, 27, 255]), force: false }),
        Op::Run(RunArgs { target: "w(1,1,1)".into(), command: "true".into(), timeout_s: 9, force: false }),
        Op::Read(ReadArgs { target: "x".into(), history_lines: 3, wait: Some(Wait::Text("ok".into())), since: Some(77), timeout_s: 5 }),
        Op::Read(ReadArgs { target: "x".into(), history_lines: 0, wait: Some(Wait::Quiet(500)), since: None, timeout_s: 60 }),
        Op::Read(ReadArgs { target: "x".into(), history_lines: 0, wait: Some(Wait::CommandEnd), since: None, timeout_s: 60 }),
        Op::Resize { target: "x".into(), cols: 100, rows: 20 },
        Op::Place { target: "x".into(), place: Where::Peek, force: true },
        Op::Parent { target: "x".into(), parent: Some("y".into()) },
        Op::Parent { target: "x".into(), parent: None },
        Op::Close { target: "x".into() },
        Op::Name { target: "x".into(), name: Some("cto".into()) },
        Op::Name { target: "x".into(), name: None },
        Op::Keep(KeepArgs { flags: None, target: "x".into(), off: false, agent: Some(AgentKind::Kimi), profile: Some(Some(2)), model: Some(Some("kimi-code/k3".into())), trust_dir: None }),
        Op::Keep(KeepArgs { flags: None, target: "x".into(), off: true, agent: None, profile: None, model: None, trust_dir: None }),
        Op::Keep(KeepArgs { flags: Some(vec!["--append-system-prompt-file".into(), "/p/x.md".into()]), target: "x".into(), off: false, agent: None, profile: None, model: None, trust_dir: None }),
        Op::Keep(KeepArgs { flags: Some(vec!["--append-system-prompt".into(), "be brief.\n\tit's \\ fine".into()]), target: "x".into(), off: false, agent: None, profile: None, model: None, trust_dir: None }),
        Op::Keep(KeepArgs { flags: Some(Vec::new()), target: "x".into(), off: false, agent: None, profile: Some(None), model: Some(None), trust_dir: Some(true) }),
        Op::Keep(KeepArgs { flags: None, target: "x".into(), off: false, agent: None, profile: None, model: None, trust_dir: Some(false) }),
        Op::Audit { limit: 7 },
        Op::HelperList { all: true },
        Op::HelperStop(HelperStop::All),
        Op::HelperExtend(HelperExtend { name: "spg#5521".into(), minutes: 60 }),
        Op::HelperStop(HelperStop::Name("spg#5521".into())),
        Op::HelperStart(HelperStartArgs {
            agent: AgentKind::Codex,
            task: "fix \"it\"\n$(x)".into(),
            cwd: Some("/w".into()),
            parent: Some("self".into()),
            model: Some("gpt-5".into()),
            profile: Some(3),
            isolation: Isolation::Host,
            mode: Some("ask".into()),
            resume: Some(Resume::From("design-a".into())),
            budget_minutes: 45,
            name: Some("reviewer".into()),
            title: Some("review the parser".into()),
            stop_at: Some(80),
            effort: Some("high".into()),
            role: Role { settings: Some("/r/role.json".into()), setting_sources: Some(vec!["project".into()]), strict_mcp: true },
        }),
        Op::HelperStart(HelperStartArgs {
            agent: AgentKind::Claude,
            task: "t".into(),
            cwd: None,
            parent: None,
            model: None,
            profile: None,
            isolation: Isolation::Host,
            mode: None,
            resume: None,
            budget_minutes: 30,
            name: None,
            title: None,
            stop_at: None,
            effort: None,
            role: Role { settings: None, setting_sources: Some(Vec::new()), strict_mcp: false },
        }),
        Op::AccountPick(AccountPickArgs { agent: "claude".into(), model: "claude-fable-5-2".into(), stop_at: Some(90), batch: Some("exp 1".into()), ppid: Some(77) }),
        Op::AccountPick(AccountPickArgs { agent: "codex".into(), model: "gpt-5.5".into(), stop_at: None, batch: None, ppid: None }),
        Op::AccountDone { run: (1 << 52) + 7 },
    ];
    for op in reqs {
        let r = Request { op, caller_thread: Some("th".into()) };
        assert_eq!(parse(&r.to_json()).unwrap(), r);
    }
}

#[test]
fn pane_control_a_helper_stop_is_a_percentage() {
    let start = |extra: &str| parse(&format!(r#"{{"op":"helper.start","args":{{"agent":"claude","task":"t"{extra}}}}}"#));
    assert!(matches!(start("").unwrap().op, Op::HelperStart(HelperStartArgs { stop_at: None, .. })));
    assert!(matches!(start(r#","stop_at":90"#).unwrap().op, Op::HelperStart(HelperStartArgs { stop_at: Some(90), .. })));
    for bad in [r#","stop_at":0"#, r#","stop_at":101"#, r#","stop_at":"x""#] {
        assert_eq!(start(bad).unwrap_err().code, ErrorCode::BadRequest, "{bad}");
    }
}

/// An effort is one of the levels; setting sources are claude's three,
/// each once, and may be none; a settings file is an absolute path.
#[test]
fn helpers_start_effort_and_role_are_checked() {
    let start = |extra: &str| parse(&format!(r#"{{"op":"helper.start","args":{{"agent":"claude","task":"t"{extra}}}}}"#));
    let args = |extra: &str| match start(extra).unwrap().op {
        Op::HelperStart(a) => a,
        _ => unreachable!(),
    };
    assert_eq!(args("").effort, None);
    assert!(args("").role.is_empty());
    assert_eq!(args(r#","effort":"High""#).effort.as_deref(), Some("high"));
    assert_eq!(args(r#","effort":"""#).effort, None);
    assert_eq!(args(r#","setting_sources":"project, user,project""#).role.setting_sources, Some(vec!["project".to_string(), "user".to_string()]));
    assert_eq!(args(r#","setting_sources":"""#).role.setting_sources, Some(Vec::new()));
    let r = args(r#","settings":"/r/a.json","strict_mcp":true"#).role;
    assert_eq!((r.settings.as_deref(), r.strict_mcp), (Some("/r/a.json"), true));
    for bad in [r#","effort":"ultra""#, r#","setting_sources":"user,policy""#, r#","settings":"rel.json""#, r#","strict_mcp":"yes""#] {
        assert_eq!(start(bad).unwrap_err().code, ErrorCode::BadRequest, "{bad}");
    }
}

#[test]
fn pane_control_only_reads_are_retried() {
    assert!(Op::List.is_read_only());
    assert!(Op::Audit { limit: 1 }.is_read_only());
    assert!(Op::HelperList { all: false }.is_read_only());
    assert!(!Op::Close { target: "x".into() }.is_read_only());
    assert!(!Op::HelperStop(HelperStop::All).is_read_only());
}

#[test]
fn helpers_start_defaults_and_refusals() {
    let r = parse(r#"{"op":"helper.start","args":{"agent":"kimi","task":"t","budget_minutes":9999,"profile":"P2"}}"#).unwrap();
    let Op::HelperStart(a) = r.op else { panic!() };
    assert_eq!((a.agent, a.isolation, a.budget_minutes, a.profile, a.resume), (AgentKind::Kimi, Isolation::Host, 360, Some(2), None));
    let r = parse(r#"{"op":"helper.start","args":{"agent":"claude","task":"t"}}"#).unwrap();
    let Op::HelperStart(a) = r.op else { panic!() };
    assert_eq!(a.budget_minutes, 30);
    for line in [
        r#"{"op":"helper.start","args":{"task":"t"}}"#,
        r#"{"op":"helper.start","args":{"agent":"gpt","task":"t"}}"#,
        r#"{"op":"helper.start","args":{"agent":"codex","task":"  "}}"#,
        r#"{"op":"helper.start","args":{"agent":"codex","task":"t","isolation":"vm"}}"#,
        r#"{"op":"helper.start","args":{"agent":"codex","task":"t","resume":"a b"}}"#,
        r#"{"op":"helper.start","args":{"agent":"claude","task":"t","resume":"--dangerously-skip-permissions"}}"#,
        r#"{"op":"helper.start","args":{"agent":"codex","task":"t","resume":" -c"}}"#,
        r#"{"op":"helper.extend","args":{"name":"h"}}"#,
        r#"{"op":"helper.extend","args":{"name":"h","minutes":0}}"#,
        r#"{"op":"helper.extend","args":{"name":"h","minutes":361}}"#,
        r#"{"op":"helper.extend","args":{"minutes":5}}"#,
        r#"{"op":"helper.stop","args":{}}"#,
        r#"{"op":"helper.fly"}"#,
    ] {
        assert_eq!(code_of(line), ErrorCode::BadRequest, "{line}");
    }
    let big = "x".repeat(64 * 1024 + 1);
    let line = format!(r#"{{"op":"helper.start","args":{{"agent":"codex","task":"{big}"}}}}"#);
    assert_eq!(code_of(&line), ErrorCode::LimitBytes);
}

#[test]
fn pane_control_open_in_a_new_window() {
    let r = parse(r#"{"op":"pane.open","args":{"new_window":true}}"#).unwrap();
    let Op::Open(a) = r.op else { panic!() };
    assert!(a.new_window && !a.shadow && a.parent.is_none(), "a new window means no shadow by default");
    for bad in [r#"{"new_window":true,"shadow":true}"#, r#"{"new_window":true,"parent":"self"}"#] {
        let line = format!(r#"{{"op":"pane.open","args":{bad}}}"#);
        assert_eq!(parse(&line).unwrap_err().code, ErrorCode::BadRequest, "{bad}");
    }
    let Op::Open(a) = parse(r#"{"op":"pane.open","args":{}}"#).unwrap().op else { panic!() };
    assert!(!a.new_window && a.shadow, "the default stays a shadow pane");
}

#[test]
fn pane_control_keep_an_empty_model_is_refused_by_name() {
    let e = parse(r#"{"op":"pane.keep","args":{"target":"x","model":""}}"#).unwrap_err();
    assert_eq!(e.code, ErrorCode::BadRequest);
    assert!(e.message.contains("`model`") && e.message.contains("\"none\""), "{}", e.message);
    let Op::Keep(k) = parse(r#"{"op":"pane.keep","args":{"target":"x","model":"none"}}"#).unwrap().op else { panic!() };
    assert_eq!(k.model, Some(None), "none clears");
    let Op::Keep(k) = parse(r#"{"op":"pane.keep","args":{"target":"x"}}"#).unwrap().op else { panic!() };
    assert_eq!(k.model, None, "left out: as kept before");
}
