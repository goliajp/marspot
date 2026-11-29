//! `marspot-peer run`: a command line on a model, on the account the app
//! chooses for that model, without a pane.  The app picks and counts the
//! account as it does a helper's; this process then becomes the command
//! with the account's home in its environment, so its input, output and
//! exit status are the command's own.
//!
//! Exit codes: the command's own once it runs; 75 when no account can
//! take the model now (the reason on stderr, the command not run); 1
//! another refusal; 2 a usage mistake; 3 no app to ask; 127 the command
//! could not be started.

use std::os::unix::process::CommandExt;
use std::process::Command;

use super::cli_args::{self, Spec, Stop};
use super::client::{self, CallError};
use super::request::run::{self, AccountPickArgs};
use super::{ErrorCode, Op, Request, Response};
use crate::json::Value;

pub const USAGE: &str = "usage:
  marspot-peer run --agent claude|codex --model MODEL [--stop-at PERCENT] [--batch NAME] -- COMMAND...
    runs COMMAND on an account that has MODEL left after its own panes, with CLAUDE_CONFIG_DIR
    (claude) or CODEX_HOME (codex) set to it; name the same model in COMMAND.  The model is never
    replaced.  Runs of one --batch (without it: of one parent process within ten minutes) stay on
    one account while it can take them.  --stop-at: no run starts on an account whose MODEL
    reading is there (95 at most; by default what the account's other panes leave).
    Exit status: COMMAND's own; 75 when no account takes MODEL now, with each account's reason";

/// The exit code when no account can take the model now (`EX_TEMPFAIL`).
pub const NO_ACCOUNT: u8 = 75;

pub fn main(args: &[String]) -> u8 {
    match parse(args) {
        Ok((pick, command)) => run(pick, &command),
        Err(stop) => cli_args::report(stop, "marspot-peer run", USAGE, 2),
    }
}

/// The request and the command the arguments ask for.
pub fn parse(args: &[String]) -> Result<(AccountPickArgs, Vec<String>), Stop> {
    let spec = Spec { flags: &[], values: &["--agent", "--model", "--stop-at", "--batch"], whole_after: None, text_after: None };
    let a = cli_args::split(args, &spec)?;
    if let Some(w) = a.pos.first() {
        return Err(format!("{w:?}: the command goes after --").into());
    }
    let command = a.tail.clone().filter(|t| !t.is_empty()).ok_or("the command is missing: put it after --")?;
    let agent = a.value("--agent").ok_or("--agent is required: claude or codex")?;
    if !matches!(agent.as_str(), "claude" | "codex") {
        return Err(format!("{agent:?}: --agent is claude or codex").into());
    }
    let model = a.value("--model").filter(|m| !m.is_empty()).ok_or("--model is required")?;
    if !run::model_ok(&model) {
        return Err(format!("{model:?}: --model {}", run::MODEL_RULE).into());
    }
    let stop_at: Option<u8> = super::cli::number(a.value("--stop-at"), "--stop-at")?;
    if stop_at.is_some_and(|p| !(1..=100).contains(&p)) {
        return Err("--stop-at is a percentage from 1 to 100".into());
    }
    let ppid = Some(std::os::unix::process::parent_id());
    Ok((AccountPickArgs { agent, model, stop_at, batch: a.value("--batch"), ppid }, command))
}

/// Ask for the account, then become `command` on it; the exit code when
/// it does not run.
fn run(pick: AccountPickArgs, command: &[String]) -> u8 {
    let req = Request { op: Op::AccountPick(pick), caller_thread: None };
    let v = match client::call(&req) {
        Ok(Response::Ok(v)) => v,
        Ok(Response::Err(r)) => {
            eprintln!("marspot-peer run: {}: {}", r.code.as_str(), r.message);
            return if r.code == ErrorCode::NoAccount { NO_ACCOUNT } else { 1 };
        }
        Err(CallError::Unreachable(e)) => {
            eprintln!("marspot-peer run: cannot reach the app ({e})");
            return 3;
        }
        Err(CallError::Lost) => {
            eprintln!("marspot-peer run: the connection was lost before the answer; nothing was run");
            return 1;
        }
    };
    if let Some(m) = v.get("moved_from").and_then(Value::i64) {
        eprintln!("marspot-peer run: the batch's account P{m} cannot take this run; it goes to P{}", v.get("profile").and_then(Value::i64).unwrap_or(0));
    }
    let err = command_for(&v, command).exec();
    eprintln!("marspot-peer run: {}: {err}", command[0]);
    127
}

/// `command` with the environment the answer `v` gives: the account's
/// variable unset, then each one it names set (none for an agent's
/// default home, which an inherited variable must not point away from).
pub fn command_for(v: &Value, command: &[String]) -> Command {
    let mut c = Command::new(&command[0]);
    c.args(&command[1..]);
    if let Some(var) = v.str_at("unset") {
        c.env_remove(var);
    }
    for e in v.get("env").map(Value::arr).unwrap_or(&[]) {
        if let (Some(k), Some(val)) = (e.str_at("name"), e.str_at("value")) {
            c.env(k, val);
        }
    }
    c
}
