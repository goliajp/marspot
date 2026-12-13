//! `marspot-peer helper …`: start an agent in a shadow pane under a
//! pane, list the helpers, stop them, give one more time.  Exit codes
//! as `pane`.

use super::cli::{ask, number, text_or_stdin};
use super::cli_args::{self, Args, Spec, Stop};
use super::request::helper::{self, AgentKind, DEFAULT_BUDGET_MIN, HelperExtend, HelperStartArgs, HelperStop, Isolation, MAX_BUDGET_MIN, Resume, Role};
use super::Op;
use crate::json::Value;

pub const USAGE: &str = "usage:
  marspot-peer helper start --agent claude|codex|gemini|kimi [--parent PANE] [--model M] [--cwd DIR]
                            [--profile N] [--mode auto|ask|FLAGS] [--resume[=NAME|ID]] [--budget MINUTES]
                            [--name LABEL] [--title WORDS] [--stop-at PERCENT] [--container]
                            [--effort LEVEL] [--settings FILE] [--setting-sources LIST] [--strict-mcp-config]
                            <task... | - | -- TASK...>
                            (--effort: low|medium|high|xhigh|max for claude, minimal…xhigh for codex;
                             --settings, --setting-sources user,project,local or \"\", --strict-mcp-config:
                             claude only, a role's settings; marspot's own hooks and tools stay)
                            (--stop-at: stopped once its model's reading on its account gets there;
                             95 at most, by default what the account's other panes leave;
                             --resume=NAME|ID: the conversation of that helper, or that conversation id)
  marspot-peer helper list [--all]
  marspot-peer helper stop <NAME | --all>
  marspot-peer helper extend NAME --minutes N   (360 minutes in all at most)
any of them takes --json for the answer as the app sent it, and -h / --help for this;
words after the first word of a text, task or command are taken as they are;
a first word that starts with - goes after --";

pub fn main(args: &[String]) -> u8 {
    match parse_cmd(args) {
        Ok((op, json)) => ask(op, json),
        Err(stop) => cli_args::report(stop, "marspot-peer helper", USAGE, 2),
    }
}

/// The op the arguments ask for.
pub fn parse(args: &[String]) -> Result<Op, Stop> {
    parse_cmd(args).map(|(op, _)| op)
}

/// The op the arguments ask for, and whether `--json` was given.
pub fn parse_cmd(args: &[String]) -> Result<(Op, bool), Stop> {
    let Some((sub, rest)) = args.split_first() else { return Err(Stop::Usage(String::new())) };
    let spec = match sub.as_str() {
        "list" | "stop" => Spec::flags(&["--json", "--all"]),
        "extend" => Spec { flags: &["--json"], values: &["--minutes"], whole_after: None, text_after: None },
        "start" => Spec {
            flags: &["--json", "--container", "--resume", "--strict-mcp-config"],
            // `--resume` takes a value only as `--resume=NAME`
            values: &[
                "--agent", "--parent", "--model", "--cwd", "--mode", "--name", "--title", "--profile", "--budget", "--stop-at", "--resume", "--effort", "--settings",
                "--setting-sources",
            ],
            // options stop at the task's first word
            whole_after: Some(1),
            text_after: None,
        },
        other => return Err(cli_args::unknown(other, rest)),
    };
    let a = cli_args::split(rest, &spec)?;
    let words = a.words();
    let all = a.flag("--all");
    let op = match (sub.as_str(), &words[..]) {
        ("list", []) => Op::HelperList { all },
        ("stop", []) if all => Op::HelperStop(HelperStop::All),
        ("stop", [name]) if !all => Op::HelperStop(HelperStop::Name(name.clone())),
        ("start", _) => Op::HelperStart(start(&a)?),
        ("extend", [name]) => {
            let minutes = number(a.value("--minutes"), "--minutes")?.ok_or("--minutes is required")?;
            if !(1..=MAX_BUDGET_MIN).contains(&minutes) {
                return Err(format!("--minutes is from 1 to {MAX_BUDGET_MIN}").into());
            }
            Op::HelperExtend(HelperExtend { name: name.clone(), minutes })
        }
        _ => return Err(Stop::Usage(String::new())),
    };
    Ok((op, a.flag("--json")))
}

fn start(a: &Args) -> Result<HelperStartArgs, Stop> {
    let agent = a.value("--agent").ok_or("--agent is required")?;
    let agent = AgentKind::parse(&agent).ok_or_else(|| format!("{agent:?}: one of claude, codex, gemini, kimi"))?;
    let profile = number(a.value("--profile"), "--profile")?;
    let budget_minutes = number(a.value("--budget"), "--budget")?.unwrap_or(DEFAULT_BUDGET_MIN);
    let stop_at: Option<u8> = number(a.value("--stop-at"), "--stop-at")?;
    if stop_at.is_some_and(|p| !(1..=100).contains(&p)) {
        return Err("--stop-at is a percentage from 1 to 100".into());
    }
    let isolation = if a.flag("--container") { Isolation::Container } else { Isolation::Host };
    if a.words().is_empty() {
        return Err("the task is missing".into());
    }
    let task = text_or_stdin(a)?;
    let effort = helper::effort_of(a.value("--effort")).map_err(|e| e.replace("`effort`", "--effort"))?;
    let settings = match a.value("--settings") {
        // a relative path is the caller's, not the app's, working directory
        Some(p) if !p.starts_with('/') => Some(std::env::current_dir().map_err(|e| e.to_string())?.join(p).to_string_lossy().into_owned()),
        p => p,
    };
    let setting_sources = a.value("--setting-sources").map(|s| helper::setting_sources_of(&s)).transpose()?;
    let role = Role { settings: helper::settings_path_of(settings).map_err(|e| e.replace("`settings`", "--settings"))?, setting_sources, strict_mcp: a.flag("--strict-mcp-config") };
    Ok(HelperStartArgs {
        agent,
        task,
        cwd: a.value("--cwd"),
        parent: a.value("--parent"),
        model: a.value("--model"),
        profile,
        isolation,
        mode: a.value("--mode"),
        resume: match a.value("--resume") {
            Some(r) if r.is_empty() || r == "last" => Some(Resume::Last),
            Some(r) => Some(Resume::From(r)),
            None => a.flag("--resume").then_some(Resume::Last),
        },
        budget_minutes,
        name: a.value("--name"),
        title: a.value("--title"),
        stop_at,
        effort,
        role,
    })
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.str_at(k).unwrap_or("-")
}

fn span(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::i64).map_or_else(|| "-".into(), |s| if s < 60 { format!("{s}s") } else { format!("{}m", s / 60) })
}

/// What `helper start` prints for the answer `v`, one entry a line.
fn start_lines(v: &Value) -> Vec<String> {
    let mut out = vec![format!(
        "started {} (id {}): {} on {}, model {}, mode {} ({}), {}",
        s(v, "name"),
        v.get("id").and_then(Value::i64).unwrap_or(0),
        s(v, "agent"),
        s(v, "account"),
        s(v, "model"),
        s(v, "mode"),
        s(v, "class"),
        s(v, "state")
    )];
    out.extend(v.get("stop_at").and_then(Value::i64).map(|p| format!("stops at {p}% of its model on that account")));
    out.extend(v.str_at("thread_id").map(|id| format!("thread {id}")));
    out.extend(v.str_at("startup_warning").map(str::to_string));
    out.extend(v.str_at("resumed").map(|c| format!("goes on with conversation {c}")));
    out.extend(v.get("launched").and_then(|l| Some(format!("effort {} ({})", l.str_at("effort")?, l.str_at("effort_from").unwrap_or("-")))));
    out.extend(v.str_at("role").map(|r| format!("role: {r}")));
    out.extend(v.str_at("placement").map(str::to_string));
    out.extend(v.str_at("note").map(|n| format!("note: {n}")));
    let others: Vec<&str> = v.get("others_in_cwd").map(Value::arr).unwrap_or(&[]).iter().filter_map(Value::str).collect();
    if !others.is_empty() {
        out.push(format!("already working in that directory: {}", others.join(", ")));
    }
    out
}

/// The effort a helper runs at as its agent reports it, else the one
/// it was started at with `?`; `!` after one that differs from it.
fn effort_cell(h: &Value) -> String {
    let seen = h.get("effective").and_then(|e| e.str_at("effort"));
    let launched = h.get("launched").and_then(|l| l.str_at("effort"));
    match (seen, launched) {
        (Some(e), _) if h.get("effective_differs").and_then(Value::bool) == Some(true) => format!("{e}!"),
        (Some(e), _) => e.to_string(),
        (None, Some(l)) => format!("{l}?"),
        (None, None) => "-".into(),
    }
}

pub(super) fn print(op: &Op, v: &Value) {
    match op {
        Op::HelperStart(_) => start_lines(v).iter().for_each(|l| println!("{l}")),
        Op::HelperList { .. } => {
            println!("{:<20}  {:<7}  {:<9}  {:<8}  {:<7}  {:>5}  {:>5}  {:>5}  task", "name", "agent", "state", "account", "effort", "up", "left", "quiet");
            for h in v.get("helpers").map(Value::arr).unwrap_or(&[]) {
                println!(
                    "{:<20}  {:<7}  {:<9}  {:<8}  {:<7}  {:>5}  {:>5}  {:>5}  {}",
                    s(h, "name"),
                    s(h, "agent"),
                    s(h, "state"),
                    s(h, "account"),
                    effort_cell(h),
                    span(h, "running_s"),
                    span(h, "budget_left_s"),
                    span(h, "quiet_s"),
                    s(h, "task")
                );
            }
        }
        Op::HelperExtend(_) => println!(
            "extended {} by {} minutes: {} minutes in all, ends at {} ({} left)",
            s(v, "name"),
            v.get("added_min").and_then(Value::i64).unwrap_or(0),
            v.get("budget_min").and_then(Value::i64).unwrap_or(0),
            s(v, "ends_at"),
            span(v, "left_s")
        ),
        _ => {
            let stopped: Vec<&str> = v.get("stopped").map(Value::arr).unwrap_or(&[]).iter().filter_map(Value::str).collect();
            println!("stopped: {}", if stopped.is_empty() { "none".to_string() } else { stopped.join(", ") });
            for f in v.get("failed").map(Value::arr).unwrap_or(&[]) {
                println!("not stopped: {} ({}: {})", s(f, "name"), s(f, "code"), s(f, "message"));
            }
            let closing: Vec<&str> = v.get("closing").map(Value::arr).unwrap_or(&[]).iter().filter_map(Value::str).collect();
            if !closing.is_empty() {
                println!("still closing: {}", closing.join(", "));
            }
        }
    }
}

#[cfg(test)]
mod helpers_cli_tests {
    use super::*;

    fn words(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn helpers_cli_shows_seconds_under_a_minute() {
        let v = crate::json::parse(r#"{"a":0,"b":59,"c":60,"d":1799,"e":null}"#).unwrap();
        assert_eq!(["a", "b", "c", "d", "e", "f"].map(|k| span(&v, k)), ["0s", "59s", "1m", "29m", "-", "-"]);
    }

    /// A helper placed past the default stop says so on a line of its
    /// own, after its stop.
    #[test]
    fn helpers_cli_start_says_it_went_past_the_default_stop() {
        let v = crate::json::parse(r#"{"name":"h","id":3,"agent":"claude","account":"P9","model":"claude-fable-5-2","mode":"auto","class":"fable","state":"starting","stop_at":95,"placement":"placed past the default stop line: no account was under it, and P9 has the most room for fable-5-2, 35.8 points of room under 95% at 23% now; it stops at 95%"}"#).unwrap();
        let lines = start_lines(&v);
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert_eq!(lines[1], "stops at 95% of its model on that account");
        assert!(lines[2].starts_with("placed past the default stop line") && lines[2].contains("35.8 points of room under 95%"), "{lines:?}");
        let under = crate::json::parse(r#"{"name":"h","id":4,"stop_at":60}"#).unwrap();
        assert!(start_lines(&under).iter().all(|l| !l.contains("past the default stop")));
    }

    #[test]
    fn helpers_cli_parses_the_three_commands() {
        let Op::HelperStart(a) = parse(&words("start --agent codex --budget 5 --resume --profile 2 fix the bug")).unwrap() else { panic!() };
        assert_eq!((a.agent, a.budget_minutes, a.resume, a.profile, a.task.as_str()), (AgentKind::Codex, 5, Some(Resume::Last), Some(2), "fix the bug"));
        let Op::HelperStart(a) = parse(&words("start --agent claude --title fix-parser --name p fix it")).unwrap() else { panic!() };
        assert_eq!((a.title.as_deref(), a.name.as_deref(), a.task.as_str()), (Some("fix-parser"), Some("p"), "fix it"));
        assert_eq!(parse(&words("list --all")).unwrap(), Op::HelperList { all: true });
        assert_eq!(parse(&words("stop --all")).unwrap(), Op::HelperStop(HelperStop::All));
        assert_eq!(parse(&words("stop spg#1")).unwrap(), Op::HelperStop(HelperStop::Name("spg#1".into())));
        assert!(parse(&words("start fix")).is_err());
        assert!(parse(&words("start --agent codex")).is_err());
        assert!(parse(&words("stop")).is_err());
    }

    /// `--resume=NAME` names the helper whose conversation goes on; a
    /// bare `--resume` before the task leaves the task's words alone.
    #[test]
    fn helpers_cli_resume_takes_a_name_or_an_id() {
        let Op::HelperStart(a) = parse(&words("start --agent codex --resume=design-a go on")).unwrap() else { panic!() };
        assert_eq!((a.resume, a.task.as_str()), (Some(Resume::From("design-a".into())), "go on"));
        let Op::HelperStart(a) = parse(&words("start --agent claude --resume=0b1c-22 go on")).unwrap() else { panic!() };
        assert_eq!(a.resume, Some(Resume::From("0b1c-22".into())));
        let Op::HelperStart(a) = parse(&words("start --agent claude --resume design-a")).unwrap() else { panic!() };
        assert_eq!((a.resume, a.task.as_str()), (Some(Resume::Last), "design-a"));
        let Op::HelperStart(a) = parse(&words("start --agent claude fix --resume=x")).unwrap() else { panic!() };
        assert_eq!((a.resume, a.task.as_str()), (None, "fix --resume=x"), "past the task's first word it is the task");
    }

    /// --effort, --settings (made absolute against the caller's
    /// directory), --setting-sources and --strict-mcp-config reach the
    /// request; the start and list lines say the effort.
    #[test]
    fn helpers_cli_effort_and_role() {
        let Op::HelperStart(a) = parse(&words("start --agent claude --effort High --settings role.json --setting-sources project,local --strict-mcp-config go")).unwrap() else { panic!() };
        assert_eq!(a.effort.as_deref(), Some("high"));
        let cwd = std::env::current_dir().unwrap().join("role.json");
        assert_eq!(a.role, Role { settings: Some(cwd.to_string_lossy().into_owned()), setting_sources: Some(vec!["project".into(), "local".into()]), strict_mcp: true });
        let Op::HelperStart(a) = parse(&["start".into(), "--agent".into(), "claude".into(), "--setting-sources".into(), String::new(), "go".into()]).unwrap() else { panic!() };
        assert_eq!((a.effort, a.role.setting_sources), (None, Some(Vec::new())));
        assert!(parse(&words("start --agent claude --effort turbo go")).is_err());
        assert!(parse(&words("start --agent claude --setting-sources policy go")).is_err());

        let v = crate::json::parse(r#"{"name":"h","launched":{"effort":"medium","effort_from":"default"},"role":"strict_mcp"}"#).unwrap();
        let lines = start_lines(&v);
        assert!(lines.contains(&"effort medium (default)".to_string()) && lines.contains(&"role: strict_mcp".to_string()), "{lines:?}");
        let row = |j: &str| effort_cell(&crate::json::parse(j).unwrap());
        assert_eq!(row(r#"{"launched":{"effort":"high"},"effective":null}"#), "high?");
        assert_eq!(row(r#"{"launched":{"effort":"high"},"effective":{"effort":"high"},"effective_differs":false}"#), "high");
        assert_eq!(row(r#"{"launched":{"effort":"high"},"effective":{"effort":"low"},"effective_differs":true}"#), "low!");
        assert_eq!(row(r#"{}"#), "-");
    }

    #[test]
    fn helpers_cli_extend_takes_a_name_and_minutes() {
        assert_eq!(parse(&words("extend spg#1 --minutes 60")).unwrap(), Op::HelperExtend(HelperExtend { name: "spg#1".into(), minutes: 60 }));
        assert_eq!(parse(&words("extend --minutes=5 spg#1")).unwrap(), Op::HelperExtend(HelperExtend { name: "spg#1".into(), minutes: 5 }));
        for bad in ["extend spg#1", "extend --minutes 5", "extend spg#1 --minutes 0", "extend spg#1 --minutes 361", "extend a b --minutes 5"] {
            assert!(parse(&words(bad)).is_err(), "{bad}");
        }
        assert!(USAGE.contains("marspot-peer helper extend NAME --minutes N"));
    }
}
