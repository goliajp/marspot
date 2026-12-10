use super::*;
use crate::plugins::handoff::history::tmp;
use crate::plugins::kimi::fixture;
use crate::plugins::kimi::pane::{launch_in, with_carry, Carry};

fn set(mode: &str) -> String {
    format!("{{\"type\":\"permission.set_mode\",\"agentId\":\"main\",\"mode\":\"{mode}\",\"time\":1796691435998}}\n")
}

const PLAN_ON: &str = "{\"type\":\"plan_mode.enter\",\"agentId\":\"main\",\"id\":\"p1\",\"time\":1}\n";
const PLAN_OFF: &str = "{\"type\":\"plan_mode.exit\",\"agentId\":\"main\",\"id\":\"p1\",\"time\":2}\n";

/// A real record with its one mode line taken out.
fn unset() -> String {
    fixture::TOOL_CALL.lines().filter(|l| !l.contains("permission.set_mode")).map(|l| format!("{l}\n")).collect()
}

#[test]
fn a_record_reads_as_its_last_mode_and_plan() {
    assert_eq!(recorded_in(fixture::TOOL_CALL).ask, Some(Ask::Auto), "as kimi wrote it");
    let base = &unset();
    assert_eq!(recorded_in(base), Recorded::default(), "a record that set no mode");
    let r = recorded_in(&format!("{}{base}{}", set("auto"), set("manual")));
    assert_eq!((r.ask, r.strange, r.plan), (Some(Ask::Manual), false, false), "the last one counts");
    let sub = "{\"type\":\"permission.set_mode\",\"agentId\":\"sub_1\",\"mode\":\"auto\",\"time\":3}\n";
    assert_eq!(recorded_in(&format!("{}{sub}", set("yolo"))).ask, Some(Ask::Yolo), "a subagent's mode is its own");
    assert_eq!(recorded_in("{\"type\":\"permission.set_mode\",\"mode\":\"auto\",\"time\":3}\n").ask, Some(Ask::Auto), "older records name no agent");
    let odd = recorded_in(&format!("{}{}", set("auto"), set("ludicrous")));
    assert_eq!((odd.ask, odd.strange), (None, true));
    assert!(recorded_in(&format!("{}{PLAN_ON}", set("auto"))).plan);
    assert!(!recorded_in(&format!("{PLAN_ON}{PLAN_OFF}")).plan);
    // a tool's output naming the event is not the event
    let quoted = "{\"type\":\"tool.result\",\"output\":\"{\\\"type\\\":\\\"permission.set_mode\\\",\\\"mode\\\":\\\"auto\\\"}\"}\n";
    assert_eq!(recorded_in(&format!("{}{quoted}", set("manual"))).ask, Some(Ask::Manual));
}

#[test]
fn a_file_is_read_as_the_text_is() {
    let home = tmp("kimi-mode-file");
    let text = format!("{}{}{PLAN_ON}", fixture::TOOL_CALL, set("yolo"));
    let wire = fixture::session(&home, fixture::ID, &text, None);
    assert_eq!(recorded(&wire), Some(recorded_in(&text)));
    assert_eq!(recorded(&home.join("gone.jsonl")), None);
}

#[test]
fn a_home_starts_in_its_configured_mode_or_manual() {
    assert_eq!(home_default(None), Some(Ask::Manual), "no config.toml");
    assert_eq!(home_default(Some("default_model = \"kimi-code/k3\"\n")), Some(Ask::Manual));
    assert_eq!(home_default(Some("default_permission_mode = \"auto\"\n")), Some(Ask::Auto));
    assert_eq!(home_default(Some("default_permission_mode = \"yolo\"\n")), Some(Ask::Yolo));
    assert_eq!(home_default(Some("default_permission_mode = \"manual\"\n")), Some(Ask::Manual));
    assert_eq!(home_default(Some("default_permission_mode = 'auto'\n")), None, "a form not read here");
    assert_eq!(home_default(Some("default_permission_mode = \"later\"\n")), None);
    assert_eq!(home_default(Some("yolo = true\n")), None);
    assert_eq!(home_default(Some("yolo = false\n")), Some(Ask::Manual));
    assert_eq!(home_default(Some("[models.\"x\"]\ndefault_permission_mode = \"auto\"\n")), Some(Ask::Manual), "a table's key is not the default");
}

/// Every source mode against every mode the target starts in.
#[test]
fn the_mode_is_kept_or_the_move_refused() {
    let src = |ask: Option<Ask>, plan: bool| Recorded { ask, strange: false, plan, unknown: None };
    let strange = Recorded { ask: None, strange: true, plan: false, unknown: None };
    let all = [Some(Ask::Manual), Some(Ask::Yolo), Some(Ask::Auto), None];
    for there in all {
        assert_eq!(flags(src(Some(Ask::Auto), false), there), Ok(vec!["--auto"]), "{there:?}");
        assert_eq!(flags(src(Some(Ask::Yolo), false), there), Ok(vec!["--yolo"]), "{there:?}");
        assert_eq!(flags(src(Some(Ask::Yolo), true), there), Ok(vec!["--yolo", "--plan"]), "{there:?}");
        let manual = flags(src(Some(Ask::Manual), false), there);
        let never_set = flags(src(None, false), there);
        let odd = flags(strange, there);
        if there == Some(Ask::Manual) {
            assert_eq!(manual, Ok(vec![]));
            assert_eq!(never_set, Ok(vec![]));
            assert_eq!(odd, Ok(vec![]), "an unknown mode goes only as manual");
            assert_eq!(flags(Recorded { unknown: Some("x"), ..Recorded::default() }, there), Ok(vec![]), "so does a mode never read");
            assert_eq!(flags(src(Some(Ask::Manual), true), there), Ok(vec!["--plan"]));
        } else {
            assert!(manual.as_ref().is_err_and(|e| e.contains("no flag to start in manual")), "{there:?}: {manual:?}");
            assert!(manual.as_ref().is_err_and(|e| e.contains("this pane's mode, manual,") || e.contains("this pane's mode, manual:")), "{there:?}: {manual:?}");
            assert!(never_set.as_ref().is_err_and(|e| e.contains("manual (none recorded)")), "{there:?}: {never_set:?}");
            assert!(odd.as_ref().is_err_and(|e| e.contains("one not known here (taken as manual)")), "{there:?}: {odd:?}");
            let gone = flags(Recorded { unknown: Some("no earlier kimi session of this pane is known"), ..Recorded::default() }, there);
            assert!(gone.as_ref().is_err_and(|e| e.starts_with("no earlier kimi session of this pane is known, so its permission mode is not;")), "{there:?}: {gone:?}");
            assert!(flags(src(Some(Ask::Manual), true), there).is_err());
        }
    }
    assert!(flags(src(Some(Ask::Manual), false), Some(Ask::Auto)).unwrap_err().contains("in auto mode"));
}

#[test]
fn a_resumed_session_starts_in_its_own_mode_before_the_flags() {
    let home = tmp("kimi-mode-there");
    assert_eq!(there(&home, None), Some(Ask::Manual), "no config.toml");
    std::fs::write(home.join("config.toml"), "default_permission_mode = \"auto\"\n").unwrap();
    assert_eq!(there(&home, None), Some(Ask::Auto));
    fixture::session(&home, fixture::ID, &format!("{}{}", fixture::TOOL_CALL, set("manual")), None);
    assert_eq!(there(&home, Some(fixture::ID)), Some(Ask::Manual), "the record's own mode");
    fixture::session(&home, fixture::ID, &unset(), None);
    assert_eq!(there(&home, Some(fixture::ID)), Some(Ask::Auto), "none recorded: the home's default applies on resume");
    fixture::session(&home, fixture::ID, &set("later"), None);
    assert_eq!(there(&home, Some(fixture::ID)), None);
    assert_eq!(there(&home, Some("session_00000000-0000-0000-0000-000000000000")), None, "a record not found");
}

/// The line a move types, by the source's mode and where it goes.
#[test]
fn a_move_starts_kimi_in_the_mode_it_left_or_not_at_all() {
    let user = tmp("kimi-mode-line");
    let target = user.join(".kimi-code-profile-2");
    std::fs::create_dir_all(&target).unwrap();
    let line = |mode: Recorded, resume: Option<&str>| {
        let carry = Carry { alias: Some("kimi-code/k3".into()), mode: Some(mode) };
        let (cmd, refused) = with_carry(carry, || launch_in(&target, &user, resume));
        (cmd.map(|c| String::from_utf8(c.to_bytes().unwrap()).unwrap()), refused)
    };
    let src = |ask: Ask, plan: bool| Recorded { ask: Some(ask), strange: false, plan, unknown: None };
    let rows: [(&str, Recorded, Option<&str>); 6] = [
        ("", src(Ask::Manual, false), Some(" kimi -m kimi-code/k3\r")),
        ("", src(Ask::Auto, true), Some(" kimi -m kimi-code/k3 --auto --plan\r")),
        ("default_permission_mode = \"auto\"\n", src(Ask::Yolo, false), Some(" kimi -m kimi-code/k3 --yolo\r")),
        ("default_permission_mode = \"auto\"\n", src(Ask::Manual, false), None),
        ("default_permission_mode = \"yolo\"\n", src(Ask::Manual, true), None),
        ("default_permission_mode = \"manual\"\n", src(Ask::Manual, true), Some(" kimi -m kimi-code/k3 --plan\r")),
    ];
    for (config, mode, want) in rows {
        std::fs::write(target.join("config.toml"), config).unwrap();
        let (got, refused) = line(mode, None);
        match want {
            Some(w) => assert!(got.as_deref().is_some_and(|g| g.ends_with(w)) && refused.is_none(), "{config:?} {mode:?}: {got:?}"),
            None => assert!(got.is_none() && refused.is_some(), "{config:?} {mode:?}: {got:?}"),
        }
    }
    // a resumed session is judged by its own record, not the file
    fixture::session(&target, fixture::ID, &set("manual"), None);
    std::fs::write(target.join("config.toml"), "default_permission_mode = \"auto\"\n").unwrap();
    let (got, refused) = line(src(Ask::Manual, false), Some(fixture::ID));
    assert!(got.is_some_and(|g| g.ends_with(&format!(" kimi --session {}\r", fixture::ID))) && refused.is_none());
    fixture::session(&target, fixture::ID, &set("auto"), None);
    assert!(line(src(Ask::Manual, false), Some(fixture::ID)).1.is_some_and(|e| e.contains("in auto mode")));
    let (got, _) = line(src(Ask::Yolo, false), Some(fixture::ID));
    assert!(got.is_some_and(|g| g.ends_with(&format!(" kimi --session {} --yolo\r", fixture::ID))));
    // a start that is not a move is left as it was
    let (cmd, refused) = with_carry(Carry::default(), || launch_in(&target, &user, None));
    assert!(cmd.is_some() && refused.is_none());
}

/// A record is read within a bound: past it, or with a mode line past
/// the line bound, the mode is not known; a long line of another kind
/// is skipped without being held.
#[test]
fn a_record_past_its_bounds_is_not_known() {
    let home = tmp("kimi-mode-bounds");
    let long = format!("{{\"type\":\"tool.result\",\"output\":\"{}\"}}\n", "x".repeat(300));
    let text = format!("{long}{}{long}", set("yolo"));
    let wire = fixture::session(&home, fixture::ID, &text, None);
    let size = text.len() as u64;
    assert_eq!(recorded_within(&wire, size, 200).map(|r| r.ask), Some(Some(Ask::Yolo)), "long lines of another kind skipped");
    assert_eq!(recorded_within(&wire, size - 1, 200), None, "a file past the bound");
    let padded = format!("{{\"type\":\"permission.set_mode\",\"agentId\":\"main\",\"mode\":\"auto\",\"pad\":\"{}\"}}\n", "x".repeat(300));
    let wire = fixture::session(&home, fixture::ID, &format!("{}{padded}", set("manual")), None);
    assert_eq!(recorded_within(&wire, 1 << 20, 200), None, "a mode line past the bound");
    assert_eq!(recorded_within(&wire, 1 << 20, 400).map(|r| r.ask), Some(Some(Ask::Auto)));
}
