use super::*;
use crate::types::{Agent, Class, Inbound, SessionId, SessionName};

fn v(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| w.to_string()).collect()
}

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("embed-args-{}-{}", std::process::id(), marspot_peer::rand::hex(4)));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn refusal(r: Result<Plan, Error>) -> Refusal {
    match r {
        Err(Error::Refused { why }) => why,
        Err(e) => panic!("{e}"),
        Ok(p) => panic!("passed: {:?}", p.pass),
    }
}

#[test]
fn only_carried_flags_pass_and_permission_flags_are_named() {
    let ok = v(&[
        "--add-dir", "/a", "/b", "--append-system-prompt-file=/p", "--system-prompt-file", "/s", "--tools", "Bash", "Edit",
        "--setting-sources", "", "--strict-mcp-config", "--disable-slash-commands", "--effort", "high",
    ]);
    let mut split = ok.clone();
    split.splice(3..4, v(&["--append-system-prompt-file", "/p"]));
    assert_eq!(plan(&ok, true).unwrap().pass, split, "every one of them passes, `--flag=value` as two words");
    for bad in ["--permission-mode", "--dangerously-skip-permissions", "--allowedTools", "--verbose", "--model"] {
        assert_eq!(refusal(plan(&v(&[bad, "x"]), true)), Refusal::FlagNotAllowed { flag: bad.into() });
    }
    assert!(plan(&v(&["--add-dir"]), true).is_err(), "a carried flag needs its value");
    assert!(plan(&v(&["--strict-mcp-config=1"]), true).is_err(), "a switch takes no value");
}

#[test]
fn settings_carry_hooks_only_and_every_other_key_is_named() {
    let d = dir();
    for key in ["permissions", "defaultMode", "sandbox", "env", "apiKeyHelper", "model", "enableAllProjectMcpServers"] {
        let f = d.join(format!("{key}.json"));
        std::fs::write(&f, format!("{{\"hooks\": {{}}, \"{key}\": 1}}")).unwrap();
        let args = v(&["--settings", f.to_str().unwrap()]);
        assert_eq!(refusal(plan(&args, true)), Refusal::SettingNotAllowed { key: key.into() });
    }
    let inline = v(&["--settings", "{\"permissions\": {\"allow\": [\"Bash\"]}}"]);
    assert_eq!(refusal(plan(&inline, true)), Refusal::SettingNotAllowed { key: "permissions".into() });
    let missing = v(&["--settings", "/no/such/settings.json"]);
    assert!(matches!(refusal(plan(&missing, true)), Refusal::LaunchFile { .. }));
    std::fs::remove_dir_all(d).unwrap();
}

fn meta(args: Vec<String>, marspot_mcp: bool, control: Control) -> Meta {
    Meta {
        id: SessionId(5),
        name: SessionName::new("w1").unwrap(),
        agent: Agent::Claude,
        model: None,
        profile: None,
        named_account: false,
        config_dir: "/nonexistent/c".into(),
        cwd: "/nonexistent/w".into(),
        args,
        class: Class::Prompting,
        resident: true,
        conversation: "u".into(),
        started_at: std::time::UNIX_EPOCH,
        helper: None,
        reach: crate::meta::Reach { marspot_mcp, inbound: Inbound::Direct, control },
    }
}

fn read(p: &str) -> Value {
    marspot_json::parse(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.iter().position(|a| a == flag).map(|i| args[i + 1].as_str())
}

/// The host's hooks and servers, and marspot's beside them; without
/// `marspot_mcp` (or without a control socket) marspot's hooks only.
/// Each launch writes the files again from the host's own, at the same
/// paths under the root.
#[test]
fn the_files_passed_merge_the_host_s_hooks_and_servers_with_marspot_s() {
    let d = dir();
    let root = Root::new(d.join("root")).unwrap();
    let settings = d.join("host-settings.json");
    std::fs::write(&settings, r#"{"hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "/h/guard"}]}]}}"#).unwrap();
    let mcp = d.join("host-mcp.json");
    std::fs::write(&mcp, r#"{"mcpServers": {"mine": {"command": "/h/server"}}}"#).unwrap();
    let args = v(&["--setting-sources", "", "--settings", settings.to_str().unwrap(), "--strict-mcp-config", "--mcp-config", mcp.to_str().unwrap()]);
    let peer = Some(Path::new("/x/marspot-peer"));

    let out = launch_args(&root, &meta(args.clone(), true, Control::Full), peer).unwrap();
    assert_eq!(&out[..3], &v(&["--setting-sources", "", "--strict-mcp-config"])[..], "{out:?}");
    let s = read(after(&out, "--settings").unwrap());
    let pre = s.at(&["hooks", "PreToolUse"]).unwrap().arr();
    assert_eq!(pre.len(), 2);
    assert_eq!(pre[0].str_at("matcher"), Some("Bash"));
    assert_eq!(pre[1].str_at("matcher"), Some("SendMessage"));
    assert!(pre[1].to_json().contains("'/x/marspot-peer' claude-hook"));
    assert_eq!(s.at(&["hooks", "PostToolUse"]).unwrap().arr()[0].str_at("matcher"), Some("ListAgents"));
    assert_eq!(s.str_at("crossSessionInbound"), Some("accept"));
    assert!(matches!(&s, Value::Obj(kv) if kv.len() == 2), "hooks and crossSessionInbound, nothing else");
    let m = read(after(&out, "--mcp-config").unwrap());
    assert_eq!(m.at(&["mcpServers", "mine", "command"]).and_then(Value::str), Some("/h/server"));
    assert_eq!(m.at(&["mcpServers", "marspot", "command"]).and_then(Value::str), Some("/x/marspot-peer"));
    assert!(after(&out, "--settings").unwrap().starts_with(root.launch_dir(5).to_str().unwrap()));

    for (mcp_on, control) in [(false, Control::Full), (true, Control::None)] {
        let out = launch_args(&root, &meta(args.clone(), mcp_on, control), peer).unwrap();
        let m = read(after(&out, "--mcp-config").unwrap());
        assert!(m.at(&["mcpServers", "marspot"]).is_none(), "{mcp_on} {control:?}");
        assert!(m.at(&["mcpServers", "mine"]).is_some());
        assert!(read(after(&out, "--settings").unwrap()).at(&["hooks", "PreToolUse"]).unwrap().to_json().contains("claude-hook"));
    }
    // no host MCP and no marspot server: no MCP file at all
    let out = launch_args(&root, &meta(Vec::new(), false, Control::Full), peer).unwrap();
    assert!(after(&out, "--mcp-config").is_none(), "{out:?}");

    // the host's own server may not take marspot's name
    std::fs::write(&mcp, r#"{"mcpServers": {"marspot": {"command": "/h/x"}}}"#).unwrap();
    assert!(matches!(refusal(plan(&args, true)), Refusal::LaunchFile { .. }));
    assert!(plan(&args, false).is_ok());
    std::fs::remove_dir_all(d).unwrap();
}

/// A relative settings or MCP path is kept absolute, so a restore from
/// another working directory reads the same file; JSON written out and
/// other flags are kept as given.
#[test]
fn settings_and_mcp_paths_are_kept_absolute() {
    let here = std::env::current_dir().unwrap();
    let args = v(&["--settings=s.json", "--mcp-config", "a.json", "/b.json", "--add-dir", "rel", "--setting-sources="]);
    let out = absolute(&args).unwrap();
    let want = [
        "--settings", &here.join("s.json").to_string_lossy(), "--mcp-config", &here.join("a.json").to_string_lossy(), "/b.json",
        "--add-dir", "rel", "--setting-sources", "",
    ]
    .map(String::from);
    assert_eq!(out, want);
    let inline = v(&["--settings", "{\"hooks\": {}}"]);
    assert_eq!(absolute(&inline).unwrap(), inline);
    assert!(matches!(absolute(&v(&["--model", "x"])), Err(Error::Refused { why: Refusal::FlagNotAllowed { .. } })));
}

fn ours_count(settings: &str, event: &str) -> usize {
    let s = read(settings);
    s.at(&["hooks", event]).map_or(0, |l| l.arr().iter().filter(|e| e.to_json().contains("claude-hook")).count())
}

/// marspot's hook is not doubled when the host's hooks or the account's
/// settings, when read, already run it; the files are this user's only;
/// with no `marspot-peer` the launch is refused rather than run without
/// the hooks.
#[test]
fn marspot_s_hook_runs_once_and_a_launch_without_it_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let d = dir();
    let root = Root::new(d.join("root")).unwrap();
    let peer = Some(Path::new("/x/marspot-peer"));
    let ours = r#"{"matcher": "SendMessage", "hooks": [{"type": "command", "command": "'/app/marspot-peer' claude-hook"}]}"#;
    let host = d.join("host.json");
    std::fs::write(&host, format!(r#"{{"hooks": {{"PreToolUse": [{ours}]}}}}"#)).unwrap();
    let out = launch_args(&root, &meta(v(&["--settings", host.to_str().unwrap()]), true, Control::Full), peer).unwrap();
    let s = after(&out, "--settings").unwrap().to_string();
    assert_eq!((ours_count(&s, "PreToolUse"), ours_count(&s, "PostToolUse")), (1, 1), "the host's own is the one: {}", read(&s).to_json());

    let account = d.join("account");
    std::fs::create_dir_all(&account).unwrap();
    std::fs::write(account.join("settings.json"), format!(r#"{{"hooks": {{"PreToolUse": [{ours}]}}}}"#)).unwrap();
    for (sources, pre) in [(None, 0), (Some("user,project"), 0), (Some(""), 1)] {
        let args = sources.map_or_else(Vec::new, |s| v(&["--setting-sources", s]));
        let m = Meta { config_dir: account.clone(), ..meta(args, true, Control::Full) };
        let out = launch_args(&root, &m, peer).unwrap();
        let s = after(&out, "--settings").unwrap();
        assert_eq!((ours_count(s, "PreToolUse"), ours_count(s, "PostToolUse")), (pre, 1), "{sources:?}");
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&root.launch_dir(5)), mode(Path::new(s)), mode(Path::new(after(&out, "--mcp-config").unwrap()))), (0o700, 0o600, 0o600));
    }

    let r = launch_args(&root, &meta(Vec::new(), true, Control::Full), None);
    assert!(matches!(r, Err(Error::Refused { why: Refusal::NoPeer })));
    std::fs::remove_dir_all(d).unwrap();
}

/// marspot's hook is told by its command whatever its matcher, and the
/// settings in the session's working directory count when the session
/// reads them.
#[test]
fn marspot_s_hook_under_any_matcher_or_in_the_working_directory_s_settings_is_not_doubled() {
    let d = dir();
    let root = Root::new(d.join("root")).unwrap();
    let peer = Some(Path::new("/x/marspot-peer"));
    let entry = |matcher: &str| format!(r#"{{"matcher": "{matcher}", "hooks": [{{"type": "command", "command": "/app/marspot-peer claude-hook"}}]}}"#);
    let settings = |event: &str, matcher: &str| format!(r#"{{"hooks": {{"{event}": [{}]}}}}"#, entry(matcher));
    let (account, work, local_only) = (d.join("account"), d.join("work"), d.join("local-only"));
    for p in [&account, &work.join(".claude"), &local_only.join(".claude")] {
        std::fs::create_dir_all(p).unwrap();
    }
    std::fs::write(account.join("settings.json"), settings("PreToolUse", "SendMessage|Edit")).unwrap();
    std::fs::write(work.join(".claude/settings.json"), settings("PostToolUse", "ListAgents")).unwrap();
    std::fs::write(local_only.join(".claude/settings.local.json"), settings("PostToolUse", "*")).unwrap();
    let cases = [
        (&account, &work, None, (0, 0)),
        (&account, &work, Some("user"), (0, 1)),
        (&account, &work, Some("project"), (1, 0)),
        (&account, &work, Some(""), (1, 1)),
        (&d, &local_only, None, (1, 0)),
        (&d, &local_only, Some("user,project"), (1, 1)),
        (&d, &local_only, Some("local"), (1, 0)),
    ];
    for (config, cwd, sources, want) in cases {
        let args = sources.map_or_else(Vec::new, |s| v(&["--setting-sources", s]));
        let m = Meta { config_dir: config.clone(), cwd: cwd.clone(), ..meta(args, true, Control::Full) };
        let out = launch_args(&root, &m, peer).unwrap();
        let s = after(&out, "--settings").unwrap();
        assert_eq!((ours_count(s, "PreToolUse"), ours_count(s, "PostToolUse")), want, "{cwd:?} {sources:?}");
    }
    std::fs::remove_dir_all(d).unwrap();
}

/// A session of either class is given crossSessionInbound "accept",
/// unless the account's settings, when the session reads them, name a
/// value of their own; a project's "accept" does not count (a stricter
/// project value is tested below).
#[test]
fn every_session_is_given_inbound_accept_unless_the_person_set_a_value() {
    let d = dir();
    let root = Root::new(d.join("root")).unwrap();
    let peer = Some(Path::new("/x/marspot-peer"));
    let (account, work) = (d.join("account"), d.join("work"));
    std::fs::create_dir_all(&account).unwrap();
    std::fs::create_dir_all(work.join(".claude")).unwrap();
    std::fs::write(work.join(".claude/settings.json"), r#"{"crossSessionInbound": "accept"}"#).unwrap();
    let given = |config: &Path, sources: Option<&str>, class: Class| {
        let args = sources.map_or_else(Vec::new, |s| v(&["--setting-sources", s]));
        let m = Meta { config_dir: config.to_path_buf(), cwd: work.clone(), class, ..meta(args, true, Control::Full) };
        let out = launch_args(&root, &m, peer).unwrap();
        read(after(&out, "--settings").unwrap()).str_at("crossSessionInbound").map(str::to_string)
    };
    for class in [Class::Prompting, Class::Bypass] {
        assert_eq!(given(&account, None, class).as_deref(), Some("accept"), "{class:?}: no account settings file");
    }
    std::fs::write(account.join("settings.json"), r#"{"model": "opus"}"#).unwrap();
    assert_eq!(given(&account, None, Class::Bypass).as_deref(), Some("accept"), "the account's file names no value");
    std::fs::write(account.join("settings.json"), r#"{"crossSessionInbound": "refuse"}"#).unwrap();
    for (sources, want) in [(None, None), (Some("user"), None), (Some("project,local"), Some("accept")), (Some(""), Some("accept"))] {
        assert_eq!(given(&account, sources, Class::Prompting).as_deref(), want, "{sources:?}");
    }
    // a file marspot cannot read as an object may still hold the person's value
    for text in ["{", "[]"] {
        std::fs::write(account.join("settings.json"), text).unwrap();
        assert_eq!(given(&account, None, Class::Bypass), None, "{text}");
    }
    std::fs::remove_dir_all(d).unwrap();
}

/// A stricter value in the working directory's project or local
/// settings, when the session reads that source, is left to stand: the
/// file written for the session names no value then.  A project file
/// that cannot be read as an object counts the same way.
#[test]
fn a_stricter_project_value_is_not_overruled() {
    let d = dir();
    let root = Root::new(d.join("root")).unwrap();
    let peer = Some(Path::new("/x/marspot-peer"));
    let (account, work) = (d.join("account"), d.join("work"));
    std::fs::create_dir_all(&account).unwrap();
    std::fs::create_dir_all(work.join(".claude")).unwrap();
    let given = |sources: Option<&str>| {
        let args = sources.map_or_else(Vec::new, |s| v(&["--setting-sources", s]));
        let m = Meta { config_dir: account.clone(), cwd: work.clone(), class: Class::Bypass, ..meta(args, true, Control::Full) };
        let out = launch_args(&root, &m, peer).unwrap();
        read(after(&out, "--settings").unwrap()).str_at("crossSessionInbound").map(str::to_string)
    };
    for (file, source) in [("settings.json", "project"), ("settings.local.json", "local")] {
        let f = work.join(".claude").join(file);
        for text in [r#"{"crossSessionInbound": "hold"}"#, r#"{"crossSessionInbound": "refuse"}"#, "{", "[]"] {
            std::fs::write(&f, text).unwrap();
            assert_eq!(given(None), None, "{file}: {text}");
            assert_eq!(given(Some(source)), None, "{file}: {text}, its source named");
            assert_eq!(given(Some("user")), Some("accept".into()), "{file}: {text}, its source not read");
        }
        std::fs::write(&f, r#"{"model": "opus"}"#).unwrap();
        assert_eq!(given(None), Some("accept".into()), "{file} names no value");
        std::fs::remove_file(&f).unwrap();
    }
    std::fs::remove_dir_all(d).unwrap();
}
