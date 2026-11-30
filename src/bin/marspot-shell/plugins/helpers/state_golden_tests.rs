//! The state decisions the shell makes from what it sees, over one set
//! of fixtures, compared line by line with a table recorded before the
//! code that makes them moved between crates: the composed pane state,
//! the pane machine's confirmations, the kernel's view of a pane, what
//! claude's transcript says it is doing, its approval prompt on screen
//! and the permission class it runs in.

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use marspot_agent::state::{Activity, Generic, JobLeader, Observation, PaneMachine, compose};
use marspot_proc::{NODEV, ProcRow, ProcTable};

use crate::pane_status::kernel::classify_pane;
use marspot_adapters::claude::activity::activity_of;
use marspot_adapters::claude::permission::{mode_in as claude_mode_in, mode_shown as claude_mode_shown};
use marspot_agent::types::class::lower;
use marspot_peer::control::AgentKind;

use super::notify::permission::asks;
use crate::plugins::claudecode::with_helpers::turns::young_child;

const RECORDED: &str = include_str!("state_golden.txt");

const TTY: u32 = 0x1000_0011;
const SSLEEP: u32 = 3;
const SRUN: u32 = 2;
const SSTOP: u32 = 4;
const SZOMB: u32 = 5;

fn row(pid: i32, ppid: i32, comm: &str, pgid: i32, tty: u32, fg: i32, start: u64, status: u32) -> ProcRow {
    ProcRow { pid, ppid, comm: comm.into(), start_unix: start, start_us: start * 1_000_000, pgid, tty_dev: tty, tty_fg_pgid: fg, status, execed: true }
}

fn generics() -> Vec<Generic> {
    let leader = JobLeader { pid: 600, comm: "claude".into(), start_unix: 100 };
    vec![
        Generic::Idle,
        Generic::PromptWithJobs { stopped: 1, running: 0 },
        Generic::PromptWithJobs { stopped: 0, running: 2 },
        Generic::Foreground { pgid: 600, leader: Some(leader) },
        Generic::Foreground { pgid: 601, leader: None },
        Generic::Unknown,
    ]
}

const ACTIVITIES: [Activity; 7] = [
    Activity::Absent,
    Activity::AwaitingUser,
    Activity::ToolPending { executing: true },
    Activity::ToolPending { executing: false },
    Activity::Working,
    Activity::Dormant,
    Activity::Unknown,
];

fn compose_lines(out: &mut String) {
    for g in generics() {
        for a in ACTIVITIES {
            for quiet in [true, false] {
                let s = compose(&g, a, quiet);
                let _ = writeln!(out, "compose {g:?} {} quiet={quiet} => {} is_quiet={} owes={}", a.label(), s.label(), s.is_quiet(), s.owes_restore());
            }
        }
    }
}

fn machine_lines(out: &mut String) {
    let fg = Generic::Foreground { pgid: 601, leader: None };
    let ticks: [(&str, Vec<(Generic, Activity, bool)>); 5] = [
        ("settles", vec![(fg.clone(), Activity::AwaitingUser, true); 5]),
        ("flicker", [Activity::Working, Activity::AwaitingUser, Activity::AwaitingUser, Activity::Working, Activity::AwaitingUser, Activity::AwaitingUser, Activity::AwaitingUser, Activity::AwaitingUser].map(|a| (fg.clone(), a, true)).to_vec()),
        ("suspended", vec![(Generic::Idle, Activity::Absent, true), (Generic::Idle, Activity::Absent, true), (Generic::Idle, Activity::Absent, true), (Generic::Idle, Activity::Absent, true), (Generic::PromptWithJobs { stopped: 1, running: 0 }, Activity::Absent, true)]),
        ("output", vec![(fg.clone(), Activity::AwaitingUser, false), (fg.clone(), Activity::AwaitingUser, true), (fg.clone(), Activity::AwaitingUser, true), (fg.clone(), Activity::AwaitingUser, false), (fg.clone(), Activity::AwaitingUser, true), (fg.clone(), Activity::AwaitingUser, true), (fg.clone(), Activity::AwaitingUser, true)]),
        ("dormant", vec![(Generic::Idle, Activity::Dormant, false); 4]),
    ];
    let base = Instant::now();
    for (name, seq) in ticks {
        let mut m = PaneMachine::new(base);
        for (i, (generic, activity, pty_quiet)) in seq.into_iter().enumerate() {
            let now = base + Duration::from_secs(i as u64);
            let change = m.observe(Observation { generic, activity, pty_quiet }, now);
            let change = change.map_or("-".to_string(), |c| format!("{}->{} held={}s", c.from.label(), c.to.label(), c.held.as_secs()));
            let _ = writeln!(out, "machine {name} tick={i} change={change} status={} quiescent={} pending={}", m.status().label(), m.quiescent(), m.pending());
        }
    }
}

fn classify_lines(out: &mut String) {
    let shell = |fg: i32| row(500, 400, "zsh", 500, TTY, fg, 1000, SSLEEP);
    let leader = row(600, 500, "claude", 600, TTY, 600, 2000, SRUN);
    let impostor = row(600, 1, "vim", 600, TTY + 1, 600, 2000, SRUN);
    let cases: [(&str, ProcRow, Option<ProcRow>, Vec<ProcRow>); 9] = [
        ("idle", shell(500), None, vec![]),
        ("stopped", shell(500), None, vec![row(600, 500, "claude", 600, TTY, 500, 2000, SSTOP)]),
        ("background", shell(500), None, vec![row(600, 500, "cargo", 600, TTY, 500, 2000, SRUN)]),
        ("zombie-and-own-group", shell(500), None, vec![row(600, 500, "gone", 600, TTY, 500, 2000, SZOMB), row(601, 500, "helper", 500, TTY, 500, 2000, SRUN)]),
        ("mixed", shell(500), None, vec![row(600, 500, "a", 600, TTY, 500, 2000, SSTOP), row(602, 500, "b", 602, TTY, 500, 2000, SRUN), row(603, 500, "c", 603, TTY, 500, 2000, SRUN)]),
        ("foreground", shell(600), Some(leader), vec![]),
        ("impostor", shell(600), Some(impostor), vec![]),
        ("no-tty", row(500, 400, "zsh", 500, NODEV, 0, 1000, SSLEEP), None, vec![]),
        ("no-fg", row(500, 400, "zsh", 500, TTY, -1, 1000, SSLEEP), None, vec![]),
    ];
    for (name, sh, lead, kids) in cases {
        let _ = writeln!(out, "classify {name} => {:?}", classify_pane(&sh, lead.as_ref(), &kids));
    }
}

const TOOL_USE: &str = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"Bash","input":{}}]}}"#;
const TEXT: &str = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"done"}]}}"#;
const LATE_TYPE: &str = r#"{"parentUuid":"p","message":{"model":"m","type":"message","content":[{"type":"tool_use","id":"t","name":"Bash","input":{}}]},"type":"assistant"}"#;
const THINKING: &str = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"thinking","thinking":"…"}]}}"#;
const RESULT: &str = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"ok"}]}}"#;
const USER: &str = r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"go on"}]}}"#;
const SYSTEM: &str = r#"{"type":"system","subtype":"turn_duration","durationMs":5733}"#;
const LAST_PROMPT: &str = r#"{"type":"last-prompt","sessionId":"s"}"#;
const MODE: &str = r#"{"type":"permission-mode","permissionMode":"default","sessionId":"s"}"#;

fn transcript_lines(out: &mut String) {
    let tails: [(&str, Option<String>); 12] = [
        ("none", None),
        ("empty", Some(String::new())),
        ("text", Some(TEXT.into())),
        ("tool-use", Some(TOOL_USE.into())),
        ("late-type", Some(LATE_TYPE.into())),
        ("thinking", Some(THINKING.into())),
        ("result", Some(format!("{TOOL_USE}\n{RESULT}"))),
        ("user", Some(format!("{TEXT}\n{USER}\n"))),
        ("text-then-bookkeeping", Some(format!("{TEXT}\n{SYSTEM}\n{LAST_PROMPT}\n{MODE}\n\n"))),
        ("tool-then-bookkeeping", Some(format!("{USER}\n{TOOL_USE}\n{SYSTEM}\n"))),
        ("only-bookkeeping", Some(format!("{SYSTEM}\n{LAST_PROMPT}"))),
        ("past-the-skip-limit", Some(format!("{TEXT}\n{}", format!("{SYSTEM}\n").repeat(64)))),
    ];
    for (name, tail) in tails {
        for young in [false, true] {
            let _ = writeln!(out, "transcript {name} young_child={young} => {}", activity_of(tail.as_deref(), young).label());
        }
    }
}

fn young_child_lines(out: &mut String) {
    let dir = marspot_term::test_env::TempDir::new("state-golden");
    let path = dir.join("t.jsonl");
    let file = std::fs::File::create(&path).unwrap();
    file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(5_000)).unwrap();
    drop(file);
    let claude = 700;
    let cases: [(&str, Vec<ProcRow>); 5] = [
        ("no-children", vec![]),
        ("older-child", vec![row(701, claude, "sh", 701, TTY, 600, 4_999, SRUN)]),
        ("same-second", vec![row(701, claude, "sh", 701, TTY, 600, 5_000, SRUN)]),
        ("younger-grandchild", vec![row(701, claude, "sh", 701, TTY, 600, 4_000, SRUN), row(702, 701, "cargo", 701, TTY, 600, 5_001, SRUN)]),
        ("younger-elsewhere", vec![row(801, 800, "sh", 801, TTY, 600, 9_000, SRUN)]),
    ];
    for (name, mut rows) in cases {
        rows.push(row(claude, 500, "claude", claude, TTY, claude, 1_000, SRUN));
        let table = ProcTable::from_rows(rows);
        let _ = writeln!(out, "young_child {name} => {}", young_child(&path, claude, &table));
    }
}

const CLAUDE_ASKS: &str = "● Ran the tests\n\n────────────────────────────────────────\n Bash command\n\n   make clean\n\n Do you want to proceed?\n ❯ 1. Yes\n   2. Yes, and don't ask again for make commands in /w\n   3. No, and tell Claude what to do differently (esc)\n\n Esc to cancel · Tab to amend\n";
const CLAUDE_QUESTION: &str = "────────────────────────────────────────\n ☐ Layout\n\n Do you want to split the file?\n\n ❯ 1. Split it\n   2. Keep one file\n   3. Type something.\n\n Enter to select · Esc to cancel\n";
const CLAUDE_EDIT: &str = "────────────────────────────────────────\n Edit file\n src/a.rs\n\n Do you want to make this edit to a.rs?\n ❯ 1. Yes\n   2. Yes, allow all edits during this session (shift+tab)\n   3. No, and tell Claude what to do differently (esc)\n";
const CLAUDE_STATUS_BELOW: &str = "────────────────────────────────────────\n Do you want to proceed?\n ❯ 1. Yes\n   2. No\n\n  ⏵⏵ auto mode on (shift+tab to cycle)\n";
const CODEX_ASKS: &str = "  Would you like to run the following command?\n\n  $ make clean\n\n› 1. Yes, proceed (y)\n  2. No, and tell Codex what to do differently (esc)\n\n  Press enter to confirm or esc to cancel\n";
const MENU: &str = "  Select a model\n\n› 1. gpt-6\n  2. gpt-6-mini\n";
const NO_CHOICES: &str = "● Done.\n\n Do you want to proceed?\n";

fn prompt_lines(out: &mut String) {
    let screens = [("claude-asks", CLAUDE_ASKS), ("claude-question", CLAUDE_QUESTION), ("claude-edit", CLAUDE_EDIT), ("claude-status-below", CLAUDE_STATUS_BELOW), ("codex-asks", CODEX_ASKS), ("menu", MENU), ("no-choices", NO_CHOICES), ("blank", "")];
    for (name, screen) in screens {
        for agent in [AgentKind::Claude, AgentKind::Codex] {
            let _ = writeln!(out, "asks {name} {agent:?} => {}", asks(agent, screen));
        }
    }
}

fn class_lines(out: &mut String) {
    let line = |m: &str| format!("{{\"type\":\"permission-mode\",\"permissionMode\":\"{m}\",\"sessionId\":\"s\"}}\n");
    let quoted = "{\"type\":\"user\",\"text\":\"\\\"permissionMode\\\":\\\"bypassPermissions\\\"\"}\n";
    let tails = [
        ("bypass", line("bypassPermissions")),
        ("switched-down", line("bypassPermissions") + &line("default")),
        ("switched-up", line("acceptEdits") + &line("bypassPermissions")),
        ("plan", line("plan")),
        ("nothing", "{\"type\":\"user\"}\n".to_string()),
        ("quoted", line("default") + quoted),
        ("cut", "\"permissionMode\":\"bypassPerm".to_string()),
    ];
    for (name, tail) in tails {
        let _ = writeln!(out, "mode_in {name} => {:?}", claude_mode_in(&tail));
    }
    let screen = |status: &str| format!("● Done.\n\n{}\n❯ \n{}\n  {status}\n", "─".repeat(40), "─".repeat(40));
    let shown = [
        ("bypass", screen("⏵⏵ bypass permissions on (shift+tab to cycle) · esc to interrupt")),
        ("auto", screen("⏵⏵ auto mode on (shift+tab to cycle)")),
        ("manual", screen("⏸ manual mode on · esc to interrupt")),
        ("accept-edits", screen("⏵⏵ accept edits on (shift+tab to cycle)")),
        ("plan", screen("⏸ plan mode on (shift+tab to cycle)")),
        ("dialog", "● Done.\n❯ 1. Yes\n  2. No\n".to_string()),
        ("scrolled-away", format!("  ⏵⏵ bypass permissions on (shift+tab to cycle)\n{}", "text\n".repeat(10))),
    ];
    for (name, s) in shown {
        let _ = writeln!(out, "mode_shown {name} => {:?}", claude_mode_shown(&s));
    }
    use marspot_agent::types::Class::{Bypass, Prompting};
    for a in [Some(Bypass), Some(Prompting), None] {
        for b in [Some(Bypass), Some(Prompting), None] {
            let _ = writeln!(out, "lower {a:?} {b:?} => {:?}", lower(a, b));
        }
    }
}

#[test]
fn helpers_pane_state_decisions_match_the_recorded_table() {
    let mut out = String::new();
    compose_lines(&mut out);
    machine_lines(&mut out);
    classify_lines(&mut out);
    transcript_lines(&mut out);
    young_child_lines(&mut out);
    prompt_lines(&mut out);
    class_lines(&mut out);
    let (got, want): (Vec<&str>, Vec<&str>) = (out.lines().collect(), RECORDED.lines().collect());
    if got != want {
        println!("--- decisions ---\n{out}--- end ---");
    }
    for (i, (g, w)) in got.iter().zip(&want).enumerate() {
        assert_eq!(g, w, "decision {} differs from the recorded one", i + 1);
    }
    assert_eq!(got.len(), want.len(), "number of decisions");
}
