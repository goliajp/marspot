use super::*;
use crate::control::ErrorCode;
use crate::control::response::Reject;
use crate::json::obj;

fn p(args: &str) -> Result<Op, crate::control::cli_args::Stop> {
    parse(&args.split(' ').map(String::from).collect::<Vec<_>>())
}

#[test]
fn pane_control_cli_names_a_pane_and_refuses_a_bad_name() {
    assert_eq!(p("set spg --name cto"), Ok(Op::Name { target: "spg".into(), name: Some("cto".into()) }));
    assert_eq!(parse(&["set".into(), "spg".into(), "--name".into(), String::new()]), Ok(Op::Name { target: "spg".into(), name: None }));
    assert!(p("set spg --name claude").is_err());
    assert!(p("set spg --name a#1").is_err());
    assert!(p("set spg").is_err(), "a name is needed");
    let Ok(Op::Open(o)) = p("open --visible --name cto") else { panic!() };
    assert_eq!(o.name.as_deref(), Some("cto"));
    assert!(p("open --name 1234").is_err());
}

#[test]
fn pane_control_cli_keeps_a_pane_and_stops_keeping_it() {
    use crate::control::{AgentKind, KeepArgs};
    assert_eq!(
        p("keep cto --agent claude --model claude-fable-5-2 --profile 3"),
        Ok(Op::Keep(KeepArgs { flags: None, target: "cto".into(), off: false, agent: Some(AgentKind::Claude), profile: Some(Some(3)), model: Some(Some("claude-fable-5-2".into())), trust_dir: None }))
    );
    assert_eq!(p("keep --off cto"), Ok(Op::Keep(KeepArgs { flags: None, target: "cto".into(), off: true, agent: None, profile: None, model: None, trust_dir: None })));
    assert_eq!(
        p("keep cto -- --append-system-prompt-file /p/cto.md"),
        Ok(Op::Keep(KeepArgs { flags: Some(vec!["--append-system-prompt-file".into(), "/p/cto.md".into()]), target: "cto".into(), off: false, agent: None, profile: None, model: None, trust_dir: None }))
    );
    // a field given as none is cleared; one not given stays as kept
    assert_eq!(
        p("keep cto --profile none --model none --flags none --trust-dir"),
        Ok(Op::Keep(KeepArgs { flags: Some(Vec::new()), target: "cto".into(), off: false, agent: None, profile: Some(None), model: Some(None), trust_dir: Some(true) }))
    );
    assert_eq!(p("keep cto --no-trust-dir"), Ok(Op::Keep(KeepArgs { flags: None, target: "cto".into(), off: false, agent: None, profile: None, model: None, trust_dir: Some(false) })));
    assert!(p("keep cto --flags x").is_err(), "--flags takes only none");
    assert!(p("keep cto --flags none -- --add-dir /w").is_err());
    assert!(p("keep --off cto --trust-dir").is_err());
    assert!(p("keep --off cto -- --add-dir /w").is_err());
    assert!(p("keep --off cto --agent codex").is_err());
    assert!(p("keep cto --agent vim").is_err());
    assert!(p("keep cto --profile 999").is_err());
    assert!(p("keep").is_err());
}

#[test]
fn pane_control_cli_reads_every_subcommand() {
    assert_eq!(p("list"), Ok(Op::List));
    assert_eq!(
        p("open --visible --cwd /w --size 80x24 -- make -j 4"),
        Ok(Op::Open(OpenArgs { cwd: Some("/w".into()), shadow: false, new_window: false, parent: None, cols: 80, rows: 24, command: Some("make -j 4".into()), name: None, agent: None, flags: Vec::new(), trust_dir: false }))
    );
    assert_eq!(
        p("open --new-window --cwd /w"),
        Ok(Op::Open(OpenArgs { cwd: Some("/w".into()), shadow: false, new_window: true, parent: None, cols: 120, rows: 40, command: None, name: None, agent: None, flags: Vec::new(), trust_dir: false }))
    );
    assert_eq!(
        p("send spg --no-enter hello there"),
        Ok(Op::Send(SendArgs { target: "spg".into(), input: Input::Text { text: "hello there".into(), enter: false }, force: false }))
    );
    assert_eq!(
        p("keys 12 --force ctrl-c enter"),
        Ok(Op::Send(SendArgs { target: "12".into(), input: Input::Keys(vec!["ctrl-c".into(), "enter".into()]), force: true }))
    );
    assert_eq!(
        p("run spg --timeout 9 cargo test -p x"),
        Ok(Op::Run(RunArgs { target: "spg".into(), command: "cargo test -p x".into(), timeout_s: 9, force: false }))
    );
    assert_eq!(
        p("read spg -n 40 --wait-text done --since 12"),
        Ok(Op::Read(ReadArgs { target: "spg".into(), history_lines: 40, wait: Some(Wait::Text("done".into())), since: Some(12), timeout_s: 110 }))
    );
    assert_eq!(p("resize 3 100x30"), Ok(Op::Resize { target: "3".into(), cols: 100, rows: 30 }));
    assert_eq!(p("place 3 peek"), Ok(Op::Place { target: "3".into(), place: Where::Peek, force: false }));
    assert_eq!(p("parent 3 #4145"), Ok(Op::Parent { target: "3".into(), parent: Some("#4145".into()) }));
    assert_eq!(p("parent 3 --top"), Ok(Op::Parent { target: "3".into(), parent: None }));
    assert!(p("parent 3").is_err() && p("parent 3 4 --top").is_err());
    assert_eq!(p("place 3 --force unpeek"), Ok(Op::Place { target: "3".into(), place: Where::Unpeek, force: true }));
    assert_eq!(p("close 3"), Ok(Op::Close { target: "3".into() }));
    assert_eq!(p("audit -n 5"), Ok(Op::Audit { limit: 5 }));
}

#[test]
fn pane_control_cli_usage_mistakes() {
    for bad in ["", "fly", "send spg", "keys spg", "run spg", "read", "read a b", "read a --wait-change --wait-exit", "resize 3 big", "place 3 moon", "read a -n", "open --new-window --visible", "open --new-window --parent 3"] {
        assert!(p(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn pane_control_cli_exit_codes() {
    let run = p("run a true").unwrap();
    assert_eq!(cli_out::exit_code(&run, &Response::Ok(obj([("exit_status", 3i64.into())]))), 3);
    assert_eq!(cli_out::exit_code(&run, &Response::Ok(obj([("reason", "timeout".into())]))), 1);
    assert_eq!(cli_out::exit_code(&Op::List, &Response::Ok(obj([]))), 0);
    assert_eq!(cli_out::exit_code(&Op::List, &Response::Err(Reject::new(ErrorCode::Disabled, "off"))), 1);
}
