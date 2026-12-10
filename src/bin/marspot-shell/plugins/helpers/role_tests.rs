use super::*;

const HOOK: &str = "'/bin/marspot-peer' claude-hook";

fn flags(role: &Role, dir: &Path, home: &Path, parent: Option<Mode>) -> Result<Vec<String>, Reject> {
    prepare(role, home, parent, Some(HOOK))?.map_or(Ok(Vec::new()), |p| write(&p, dir))
}

fn role(settings: Option<&Path>, sources: Option<&[&str]>, strict: bool) -> Role {
    Role {
        settings: settings.map(|p| p.to_string_lossy().into_owned()),
        setting_sources: sources.map(|s| s.iter().map(|x| x.to_string()).collect()),
        strict_mcp: strict,
    }
}

/// A helper's directory and an account home under a fresh temp dir.
fn dirs(name: &str) -> (marspot_term::test_env::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let t = marspot_term::test_env::TempDir::new(name);
    let (dir, home) = (t.path().join("h"), t.path().join("acct"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    (t, dir, home)
}

/// The commands of the entries under `event` in settings `v`.
fn commands(v: &Value, event: &str) -> Vec<String> {
    let entries = v.at(&["hooks", event]).map_or(&[][..], Value::arr);
    entries.iter().flat_map(|e| e.get("hooks").map_or(&[][..], Value::arr)).filter_map(|h| h.str_at("command")).map(str::to_string).collect()
}

/// No role, no flags; a role's file goes to claude only as marspot's
/// copy in the helper's directory.
#[test]
fn helpers_a_role_is_written_as_the_helpers_own_settings() {
    let (t, dir, home) = dirs("helper-role");
    assert!(flags(&Role::default(), &dir, &home, None).unwrap().is_empty());
    assert_eq!(flags(&role(None, None, true), &dir, &home, None).unwrap(), ["--strict-mcp-config"], "leaving MCP servers out is neutral");

    let file = t.path().join("role.json");
    std::fs::write(&file, r#"{"outputStyle":"plain","language":"en"}"#).unwrap();
    let f = flags(&role(Some(&file), None, false), &dir, &home, Some(Mode::Prompting)).unwrap();
    let own = dir.join("settings.json");
    assert_eq!(f, ["--settings".to_string(), own.to_string_lossy().into_owned()]);
    let written = json::parse(&std::fs::read_to_string(&own).unwrap()).unwrap();
    assert_eq!(written.str_at("outputStyle"), Some("plain"));
    assert!(written.get("hooks").is_none(), "the account's file is read: marspot's entries come from there");
}

/// Without the account's file, marspot's own entries are in the
/// helper's: its hooks, the status line, delivery of messages; a role's
/// own hooks are kept beside them.
#[test]
fn helpers_a_role_without_user_settings_keeps_marspots_entries() {
    let (t, dir, home) = dirs("helper-role-user");
    std::fs::write(home.join("settings.json"), r#"{"statusLine":{"type":"command","command":"/bin/ms status"},"model":"fable"}"#).unwrap();
    let f = flags(&role(None, Some(&[]), true), &dir, &home, Some(Mode::Bypass)).unwrap();
    let own = dir.join("settings.json").to_string_lossy().into_owned();
    assert_eq!(f, ["--settings", own.as_str(), "--setting-sources", "", "--strict-mcp-config"]);
    let written = json::parse(&std::fs::read_to_string(&own).unwrap()).unwrap();
    assert_eq!(written.at(&["statusLine", "command"]).and_then(Value::str), Some("/bin/ms status"));
    assert_eq!(written.str_at("crossSessionInbound"), Some("accept"));
    assert!(written.get("model").is_none(), "only marspot's entries are taken from the account's file");
    for event in ["PreToolUse", "PostToolUse", "Stop", "UserPromptSubmit"] {
        assert_eq!(commands(&written, event), [HOOK], "{event}");
    }

    let file = t.path().join("role.json");
    std::fs::write(&file, r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"/bin/theirs"}]}]}}"#).unwrap();
    flags(&role(Some(&file), Some(&["project"]), false), &dir, &home, Some(Mode::Bypass)).unwrap();
    let written = json::parse(&std::fs::read_to_string(&own).unwrap()).unwrap();
    assert_eq!(commands(&written, "Stop"), ["/bin/theirs", HOOK]);
}

/// Without marspot-peer there are no hooks to give a helper that does
/// not read the account's file: it is refused, not started without them.
/// One that reads the account's file has them from there.
#[test]
fn helpers_a_role_without_user_settings_needs_marspot_peer() {
    let (_t, _dir, home) = dirs("helper-role-peer");
    let r = prepare(&role(None, Some(&["project", "local"]), false), &home, Some(Mode::Bypass), None).unwrap_err();
    assert_eq!(r.code, ErrorCode::NotSupported);
    assert!(r.message.contains("marspot-peer is not installed"), "{}", r.message);
    assert!(prepare(&role(None, None, true), &home, Some(Mode::Bypass), None).unwrap().is_some());
}

/// Keys that would turn off marspot's hooks or act on the whole account
/// are refused under any parent, and so are hooks marspot's entries
/// cannot be added to.
#[test]
fn helpers_a_role_never_turns_off_marspots_hooks_or_cleans_the_account() {
    let (t, dir, home) = dirs("helper-role-refused");
    let file = t.path().join("role.json");
    let start = |body: &str, sources: Option<&[&str]>| {
        std::fs::write(&file, body).unwrap();
        flags(&role(Some(&file), sources, false), &dir, &home, Some(Mode::Bypass)).map_err(|r| r.message)
    };
    for k in ["statusLine", "crossSessionInbound", "disableAllHooks", "allowManagedHooksOnly", "cleanupPeriodDays", "model", "effortLevel"] {
        let e = start(&format!("{{\"{k}\":1}}"), None).unwrap_err();
        assert!(e.contains(k), "{k}: {e}");
    }
    for hooks in [r#""x""#, "[]", r#"{"Stop":{}}"#, r#"{"Stop":["x"]}"#] {
        for sources in [None, Some(&[][..])] {
            let e = start(&format!("{{\"hooks\":{hooks}}}"), sources).unwrap_err();
            assert!(e.contains("not shaped"), "{hooks}: {e}");
        }
    }
}

/// Under a parent that asks, a role sets only neutral keys, turns no
/// plugin on or off and reads every settings file; under a bypass
/// parent anything but the refused keys.
#[test]
fn helpers_a_role_stays_within_the_parents_class() {
    let (t, dir, home) = dirs("helper-role-class");
    let file = t.path().join("role.json");
    let start = |body: &str, sources: Option<&[&str]>, parent: Option<Mode>| {
        std::fs::write(&file, body).unwrap();
        flags(&role(Some(&file), sources, false), &dir, &home, parent)
    };
    let asks = Some(Mode::Prompting);
    let msg = |r: Result<Vec<String>, Reject>| r.unwrap_err().message;
    assert!(msg(start(r#"{"permissions":{"allow":["Bash"]}}"#, None, asks)).contains("permissions"));
    assert!(msg(start(r#"{"hooks":{}}"#, None, None)).contains("cannot read"));
    assert!(msg(start(r#"{"enabledPlugins":{"x@y":true}}"#, None, asks)).contains("enabledPlugins"));
    assert!(msg(start(r#"{"enabledPlugins":{"guard@y":false}}"#, None, asks)).contains("enabledPlugins"), "turning a plugin off can drop its guards");
    assert!(start(r#"{"enabledPlugins":{"guard@y":false}}"#, None, Some(Mode::Bypass)).is_ok());
    assert!(msg(start("{}", Some(&["project"]), asks)).contains("setting sources"));
    assert!(start("{}", Some(&["local", "user", "project"]), asks).is_ok(), "all three is the default");
    assert!(start(r#"{"permissions":{"allow":["Bash"]},"hooks":{}}"#, Some(&["project"]), Some(Mode::Bypass)).is_ok());
    assert!(msg(start("[1]", None, Some(Mode::Bypass))).contains("not a JSON object"));
    assert!(msg(start(&format!("{{\"outputStyle\":\"{}\"}}", "x".repeat(MAX_BYTES as usize)), None, Some(Mode::Bypass))).contains("256 KiB"));
    assert!(msg(flags(&role(Some(&t.path().join("none.json")), None, false), &dir, &home, Some(Mode::Bypass))).contains("none.json"));
    assert!(msg(flags(&role(Some(t.path()), None, false), &dir, &home, Some(Mode::Bypass))).contains("256 KiB"), "a directory");
}

/// A key repeated in one object is refused wherever it is: marspot's
/// reader acts on the first copy, Claude Code on the last, so an empty
/// last copy of Stop would drop marspot's hooks after passing the check.
#[test]
fn helpers_a_role_that_repeats_a_key_is_refused() {
    let (t, dir, home) = dirs("helper-role-repeat");
    let file = t.path().join("role.json");
    let start = |body: &str| {
        std::fs::write(&file, body).unwrap();
        flags(&role(Some(&file), Some(&[]), false), &dir, &home, Some(Mode::Bypass)).map_err(|r| r.message)
    };
    for (body, key) in [
        (r#"{"hooks":{"Stop":[{"hooks":[]}],"Stop":[]}}"#, "Stop"),
        (r#"{"hooks":{"Stop":[]},"hooks":{}}"#, "hooks"),
        (r#"{"outputStyle":"a","outputStyle":"b"}"#, "outputStyle"),
        (r#"{"hooks":{"Stop":[{"hooks":[],"hooks":[]}]}}"#, "hooks"),
        (r#"{"env":{"X":"1","X":"2"}}"#, "X"),
    ] {
        let e = start(body).unwrap_err();
        assert!(e.contains(&format!("repeat the key {key}")), "{body}: {e}");
    }
    assert!(start(r#"{"hooks":{"Stop":[{"hooks":[]}],"PreToolUse":[]}}"#).is_ok());
}

/// Under any parent a role keeps the helper on its account's model,
/// effort and credentials: env that picks them and credential helpers
/// are refused, other env is taken under a bypass parent.
#[test]
fn helpers_a_role_never_moves_the_helper_off_its_account() {
    let (t, dir, home) = dirs("helper-role-env");
    let file = t.path().join("role.json");
    let start = |body: &str| {
        std::fs::write(&file, body).unwrap();
        flags(&role(Some(&file), None, false), &dir, &home, Some(Mode::Bypass)).map_err(|r| r.message)
    };
    for k in ["ANTHROPIC_BASE_URL", "ANTHROPIC_DEFAULT_OPUS_MODEL", "ANTHROPIC_API_KEY", "CLAUDE_CODE_USE_BEDROCK", "CLAUDE_CODE_SUBAGENT_MODEL", "CLAUDE_CODE_EFFORT_LEVEL", "MAX_THINKING_TOKENS", "CLAUDE_CODE_OAUTH_TOKEN", "CLAUDE_CONFIG_DIR"] {
        let e = start(&format!("{{\"env\":{{\"{k}\":\"x\"}}}}")).unwrap_err();
        assert!(e.contains(k), "{k}: {e}");
    }
    for k in ["apiKeyHelper", "awsAuthRefresh", "awsCredentialExport", "forceLoginMethod", "forceLoginOrgUUID"] {
        let e = start(&format!("{{\"{k}\":\"/bin/x\"}}")).unwrap_err();
        assert!(e.contains(k), "{k}: {e}");
    }
    assert!(start(r#"{"env":"x"}"#).unwrap_err().contains("not an object"));
    assert!(start(r#"{"env":{"RUST_LOG":"debug"}}"#).is_ok());
}
