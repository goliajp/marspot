//! Which launch flags are carried over, how they are kept per pane, and
//! that a move between agents and a cold restore start the agent with
//! them.

use marspot_proc::ProcId;
use marspot_peer::control::AgentKind;
use marspot_term::test_env::{EnvGuard, TempDir, sandbox_state_dir};

use super::*;
use super::carry::present;
use crate::plugins::handoff::{Leaving, switch_op};
use crate::plugins::pty_op::{PtyOp, StepKind};

fn w(s: &str) -> Vec<String> {
    s.split_whitespace().map(String::from).collect()
}

/// The text every step of `op` types.
fn typed(op: &PtyOp) -> Vec<String> {
    op.steps.iter().filter_map(|s| match &s.kind {
        StepKind::Send(b) => Some(String::from_utf8_lossy(b).into_owned()),
        _ => None,
    }).collect()
}

/// The prompt, MCP, settings and directory flags are read off an
/// agent's argv; permission flags, tool lists, codex's `-c` and anything
/// else are not, whatever their spelling, and are refused when given,
/// as are the settings flags: only a helper's role starts a claude on them.
#[test]
fn only_the_listed_flags_are_carried_and_never_a_permission_flag() {
    let claude = w(
        "--mcp-config /s/a.json /s/b.json --permission-mode bypassPermissions --permission-mode auto --permission-mode=auto --dangerously-skip-permissions --allowedTools Bash \
         --settings /s/x.json --append-system-prompt-file /p/role.md --add-dir=/w/lib --system-prompt-file /p/sys.md --resume u-1 -- --add-dir /no",
    );
    assert_eq!(
        allow::carried(AgentKind::Claude, &claude),
        w("--mcp-config /s/a.json --mcp-config /s/b.json --settings /s/x.json --append-system-prompt-file /p/role.md --add-dir /w/lib --system-prompt-file /p/sys.md"),
    );
    // none of claude's settings files is a value; --strict-mcp-config is not carried
    let none = vec!["--setting-sources".to_string(), String::new(), "--strict-mcp-config".to_string(), "--append-system-prompt".to_string(), String::new()];
    assert_eq!(allow::carried(AgentKind::Claude, &none), none[..2].to_vec());
    let one = vec!["--append-system-prompt".to_string(), "be brief; -- say little".to_string()];
    assert_eq!(allow::carried(AgentKind::Claude, &one), one, "a value is taken whole, whatever it holds");
    let codex = w("resume t-1 -a never -s danger-full-access --yolo -c model_instructions_file=/p/x.md --config developer_instructions=y -p work --add-dir /w/lib");
    assert_eq!(allow::carried(AgentKind::Codex, &codex), w("--add-dir /w/lib"));
    let gemini = w("--yolo --approval-mode yolo --include-directories /w/a /w/b --allowed-mcp-server-names x");
    assert_eq!(allow::carried(AgentKind::Gemini, &gemini), w("--include-directories /w/a --include-directories /w/b"));
    assert!(allow::carried(AgentKind::Kimi, &w("--yolo --auto -m k3 --session s")).is_empty());

    for (agent, refused) in [
        (AgentKind::Claude, "--permission-mode bypassPermissions"),
        (AgentKind::Claude, "--dangerously-skip-permissions"),
        (AgentKind::Claude, "--allowedTools Bash"),
        (AgentKind::Claude, "--settings /s/x.json"),
        (AgentKind::Claude, "--setting-sources project"),
        (AgentKind::Codex, "-c model_instructions_file=/p/x.md"),
        (AgentKind::Codex, "--config model=gpt-5.5"),
        (AgentKind::Codex, "-s danger-full-access"),
        (AgentKind::Gemini, "--yolo"),
        (AgentKind::Kimi, "--add-dir /w"),
    ] {
        let e = allow::carried_given(agent, &w(refused)).unwrap_err();
        assert!(e.contains("is not a flag marspot keeps"), "{refused}: {e}");
    }
    assert_eq!(allow::carried_given(AgentKind::Claude, &w("--add-dir /a /b --mcp-config /m.json")).unwrap(), w("--add-dir /a --add-dir /b --mcp-config /m.json"));
    assert!(allow::carried_given(AgentKind::Claude, &w("--append-system-prompt-file")).unwrap_err().contains("needs a value"));
}

/// The MCP config marspot gives every claude it starts is its own to
/// add again, so it is not kept as the pane's.
#[test]
fn marspot_s_own_mcp_config_is_not_kept() {
    let state = sandbox_state_dir();
    let own = state.path().join("claude-mcp.json").display().to_string();
    let argv = vec!["--mcp-config".to_string(), own, "--allowedTools".into(), "mcp__marspot".into(), "--mcp-config".into(), "/p/mine.json".into()];
    assert_eq!(own_dropped(Agent::Claude, &argv), w("--mcp-config /p/mine.json"));
}

/// A pane with no row, a file from before there was one, and lines that
/// do not read all give no flags; a seen argv without the flags leaves a
/// given row as it is, and takes a seen one away.
#[test]
fn rows_read_back_and_old_or_broken_ones_give_no_flags() {
    let _state = sandbox_state_dir();
    assert!(of(7, Agent::Claude).is_empty(), "no file yet");
    let text = "7\tclaude\tgiven\t--append-system-prompt-file\t/p/role.md\n\
                8\tcodex\tseen\n\
                9\tclaude\tseen\t--permission-mode\tbypassPermissions\n\
                x\tclaude\tseen\t--add-dir\t/w\n\
                10\tkimi\tseen\t--add-dir\t/w\n\
                11\tgemini\tmaybe\t--include-directories\t/w\n\
                12\tcodex\tseen\t--add-dir\t/w/lib\n";
    let rows = decode(text);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(encode(&rows), "7\tclaude\tgiven\t--append-system-prompt-file\t/p/role.md\n12\tcodex\tseen\t--add-dir\t/w/lib\n");
    assert_eq!(decode(&encode(&rows)), rows);

    let mut rows = rows;
    assert!(!put(&mut rows, 7, Agent::Claude, Source::Seen, Vec::new()), "a wrapper may hide what was given");
    assert!(put(&mut rows, 12, Agent::Codex, Source::Seen, Vec::new()), "the codex now runs without it");
    assert!(put(&mut rows, 7, Agent::Claude, Source::Seen, w("--add-dir /w/x")), "seen with flags of its own");
    assert_eq!(rows, vec![Row { sid: 7, agent: Agent::Claude, source: Source::Seen, words: w("--add-dir /w/x"), left_out: Vec::new() }]);

    // kept panes written before there were flags read as they did
    std::fs::write(marspot_term::paths::state_root().join("kept-panes.tsv"), "cto\t/w/cto\tclaude\t2\tclaude-fable-5-2\t7\n").unwrap();
    assert_eq!(marspot_term::kept_panes::read().len(), 1);
}

/// Flags given for a pane stay its own: another pane, another agent and
/// a pane opened again for a kept one each get only theirs.
#[test]
fn flags_are_kept_per_pane_and_agent_and_follow_a_reopened_kept_pane() {
    let _state = sandbox_state_dir();
    std::fs::create_dir_all(marspot_term::session_registry::session_dir(21)).unwrap();
    give(21, Agent::Claude, w("--append-system-prompt-file /p/cto.md"));
    give(21, Agent::Codex, w("--add-dir /w/lib"));
    assert_eq!(of(21, Agent::Claude), w("--append-system-prompt-file /p/cto.md"));
    assert!(of(22, Agent::Claude).is_empty(), "a helper in the same directory is another pane");
    moved(21, 23);
    assert_eq!(of(23, Agent::Codex), w("--add-dir /w/lib"));
    let text = std::fs::read_to_string(marspot_term::paths::state_root().join(FILE)).unwrap();
    assert!(text.contains("21\tclaude\tgiven\t--append-system-prompt-file\t/p/cto.md\n"), "{text}");
    give(21, Agent::Claude, Vec::new());
    assert!(of(21, Agent::Claude).is_empty(), "given none: taken away");
}

/// A switch to claude starts it with the flags the pane keeps for
/// claude, after its own; a file that is gone is left out of this start
/// and kept on record, and the flags kept for codex stay out.
#[test]
fn a_switch_starts_the_agent_with_the_pane_s_flags() {
    let dir = TempDir::new("switch-flags");
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", dir.join("state"));
    let role = dir.join("role.md");
    std::fs::write(&role, "you are the cto\n").unwrap();
    let gone = dir.join("gone.json");
    let flags = vec!["--append-system-prompt-file".into(), role.display().to_string(), "--mcp-config".into(), gone.display().to_string()];
    give(31, Agent::Claude, flags.clone());
    give(31, Agent::Codex, w("--add-dir /w/codex-only"));
    let leaving = Leaving {
        agent: Agent::Codex,
        proc: ProcId { pid: 1, start_us: 0 },
        shell_pid: 1,
        home: dir.join("codex-home"),
        session_id: None,
        cwd: None,
        go_on: false,
        asked: false,
    };
    let op = switch_op(31, leaving, Agent::Claude, 3, dir.join(".claude-profile-3")).expect("a line");
    let line = typed(&op).into_iter().find(|t| t.contains(" claude ")).expect("the claude line");
    assert!(line.contains(" --model opus --append-system-prompt-file ") && line.contains(&role.display().to_string()), "{line}");
    assert!(!line.contains("gone.json") && !line.contains("codex-only"), "{line}");
    assert_eq!(of(31, Agent::Claude), flags, "the missing file stays on record");
}

/// A gemini put back after a restart gets the directories its pane
/// was started with.
#[test]
fn a_cold_restore_starts_the_agent_with_the_pane_s_flags() {
    use crate::plugins::cold_resume::{Kind, LastSession, restore_op};
    let _state = sandbox_state_dir();
    give(41, Agent::Gemini, w("--include-directories /w/lib --include-directories /w/docs"));
    let kind = Kind { agent: Agent::Gemini, op_name: "gemini.cold_restore", looks_like: |_| false, in_pane: |_| false };
    let shell = ProcId { pid: 4242, start_us: 1 };
    let row = LastSession { sid: 41, session: "s-1".into(), home: "/Users/x/.gemini-profile-2".into(), cwd: Some("/w/proj".into()), model: None, shell };
    let line = typed(&restore_op(kind, &row, shell).expect("a line")).concat();
    assert!(line.contains("gemini --resume s-1 --include-directories /w/lib --include-directories /w/docs"), "{line}");
    let other = LastSession { sid: 42, ..row };
    let line = typed(&restore_op(kind, &other, shell).expect("a line")).concat();
    assert!(!line.contains("--include-directories"), "another pane's: {line}");
}

#[test]
fn a_relative_file_is_looked_for_where_the_agent_starts() {
    let dir = TempDir::new("flags-relative");
    std::fs::write(dir.join("role.md"), "x").unwrap();
    let words = w("--append-system-prompt-file role.md --system-prompt-file missing.md --add-dir not-checked");
    let d = dir.path().to_str();
    assert_eq!(present(1, &words, d), w("--append-system-prompt-file role.md --add-dir not-checked"));
    assert_eq!(present(1, &words, None), words, "no directory to look in: passed as they are");
}

/// A claude that starts itself again in place, same pid and start time,
/// under other flags: the flags of the new argv are read.
#[test]
fn an_agent_started_again_in_place_has_its_new_flags_read() {
    use crate::observe::tests::{entry, row};
    let _state = sandbox_state_dir();
    let sid = 31;
    std::fs::create_dir_all(marspot_term::session_registry::session_dir(sid)).unwrap();
    let look = |argv: &str| {
        let table = marspot_proc::ProcTable::from_rows(vec![row(10, 1, "zsh"), row(30, 10, "2.1.335")]);
        let words: std::sync::Arc<[String]> = w(argv).into();
        Observation::from_parts(std::time::Instant::now(), table, vec![(entry(sid, 1, 10), true)], move |r| (r.pid == 30).then(|| words.clone()))
    };
    fn front(s: &Session) -> Option<&Proc> {
        s.descendants.iter().find(|p| p.row.pid == 30)
    }
    let first = look("claude --add-dir /w/a");
    note(&first, Agent::Claude, front);
    assert_eq!(of(sid, Agent::Claude), w("--add-dir /w/a"));
    let again = look("/u/.local/share/claude/versions/2.1.335 --add-dir /w/b");
    note(&again, Agent::Claude, front);
    assert_eq!(of(sid, Agent::Claude), w("--add-dir /w/b"), "the same process under a new argv");
}

/// claude's auto permission mode is switched off: a claude started in
/// it, however spelt, is started again with `--permission-mode default`,
/// as is one started in default; no other mode is carried, nor one
/// after `--`, nor one for another agent.  The row reads back.
#[test]
fn a_claude_started_in_auto_or_default_is_started_again_in_default() {
    let _state = sandbox_state_dir();
    let default = w("--add-dir /w/lib --permission-mode default");
    for argv in [
        "--add-dir /w/lib --permission-mode auto",
        "--permission-mode=auto --add-dir /w/lib",
        "--permission-mode bypassPermissions --add-dir /w/lib --permission-mode auto",
        "--add-dir /w/lib --permission-mode default",
    ] {
        assert_eq!(own_dropped(Agent::Claude, &w(argv)), default, "{argv}");
    }
    for argv in [
        "--add-dir /w/lib",
        "--add-dir /w/lib --permission-mode bypassPermissions",
        "--permission-mode auto --add-dir /w/lib --permission-mode=acceptEdits",
        "--permission-mode plan --add-dir /w/lib",
        "--add-dir /w/lib -- --permission-mode auto",
    ] {
        assert_eq!(own_dropped(Agent::Claude, &w(argv)), w("--add-dir /w/lib"), "{argv}");
    }
    assert!(own_dropped(Agent::Codex, &w("--permission-mode auto")).is_empty());
    let rows = vec![Row { sid: 5, agent: Agent::Claude, source: Source::Seen, words: default.clone(), left_out: Vec::new() }];
    assert_eq!(decode(&encode(&rows)), rows);
    assert!(decode("5\tclaude\tseen\t--permission-mode\tauto\n").is_empty(), "auto never reads back");
    assert!(allow::carried_given(AgentKind::Claude, &w("--permission-mode default")).is_err(), "nor is it given");
}

/// A claude seen running with `--permission-mode auto`, then moved to
/// codex and back, starts with `--permission-mode default`, and its own
/// start read back leaves the row as it is.
#[test]
fn a_pane_seen_in_auto_mode_is_switched_back_in_default() {
    use crate::observe::tests::{entry, row};
    let dir = TempDir::new("switch-mode");
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", dir.join("state"));
    let sid = 32;
    std::fs::create_dir_all(marspot_term::session_registry::session_dir(sid)).unwrap();
    let look = |argv: &str| {
        let table = marspot_proc::ProcTable::from_rows(vec![row(10, 1, "zsh"), row(30, 10, "claude")]);
        let words: std::sync::Arc<[String]> = w(argv).into();
        Observation::from_parts(std::time::Instant::now(), table, vec![(entry(sid, 1, 10), true)], move |r| (r.pid == 30).then(|| words.clone()))
    };
    fn front(s: &Session) -> Option<&Proc> {
        s.descendants.iter().find(|p| p.row.pid == 30)
    }
    note(&look("claude --permission-mode=auto"), Agent::Claude, front);
    assert_eq!(of(sid, Agent::Claude), w("--permission-mode default"));
    let leaving = Leaving {
        agent: Agent::Codex,
        proc: ProcId { pid: 1, start_us: 0 },
        shell_pid: 1,
        home: dir.join("codex-home"),
        session_id: None,
        cwd: None,
        go_on: false,
        asked: false,
    };
    let op = switch_op(sid, leaving, Agent::Claude, 3, dir.join(".claude-profile-3")).expect("a line");
    let line = typed(&op).into_iter().find(|t| t.contains(" claude ")).expect("the claude line");
    assert!(line.contains(" --permission-mode default") && !line.contains("=auto") && !line.contains("mode auto"), "{line}");
    note(&look("claude --model opus --permission-mode default"), Agent::Claude, front);
    assert_eq!(of(sid, Agent::Claude), w("--permission-mode default"), "marspot's own start keeps it");
}
