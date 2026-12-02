//! `marspot-peer run`: a command line on a model, on the account the app
//! chooses for that model, without a pane.  The app picks and counts the
//! account as it does a helper's; the command then runs with the
//! account's home in its environment, its input, output and exit status
//! its own: as this process's child where the app counts the run until
//! it ends (`cli_run_wait`), else by this process becoming it.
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
  marspot-peer run --agent claude|codex --model MODEL [--stop-at PERCENT] [--batch NAME] [--quiet] -- COMMAND...
    runs COMMAND on an account that has MODEL left after its own panes, with CLAUDE_CONFIG_DIR
    (claude) or CODEX_HOME (codex) set to it; name the same model in COMMAND.  The model is never
    replaced.  Runs of one --batch (without it: of one parent process within ten minutes) stay on
    one account while it can take them.  --stop-at: no run starts on an account whose MODEL
    reading is there (95 at most; by default what the account's other panes leave).
    Before COMMAND starts, one line on stderr names the account and its readings
    (MODEL against its own limit where it has one, the week, the stop in force); --quiet
    leaves it out.
    Exit status: COMMAND's own; 75 when no account takes MODEL now, with each account's reason";

/// The exit code when no account can take the model now (`EX_TEMPFAIL`).
pub const NO_ACCOUNT: u8 = 75;

pub fn main(args: &[String]) -> u8 {
    match parse(args) {
        Ok((pick, command, quiet)) => run(pick, &command, quiet),
        Err(stop) => cli_args::report(stop, "marspot-peer run", USAGE, 2),
    }
}

/// The request, the command the arguments ask for, and whether the
/// line saying where it landed is left out.
pub fn parse(args: &[String]) -> Result<(AccountPickArgs, Vec<String>, bool), Stop> {
    let spec = Spec { flags: &["--quiet"], values: &["--agent", "--model", "--stop-at", "--batch"], whole_after: None, text_after: None };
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
    Ok((AccountPickArgs { agent, model, stop_at, batch: a.value("--batch"), ppid }, command, a.flag("--quiet")))
}

/// Ask for the account, then become `command` on it; the exit code when
/// it does not run.
fn run(pick: AccountPickArgs, command: &[String], quiet: bool) -> u8 {
    let (model, batch) = (pick.model.clone(), pick.batch.clone());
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
    if !quiet {
        eprintln!("{}", landed_line(&model, &v, batch.as_deref()));
        if let Some(p) = placement_line(&v) {
            eprintln!("{p}");
        }
    }
    // an app that counts the run until it ends gives it an id; one that
    // does not is left to its own count, and the command takes this process
    if let Some(id) = v.get("run").and_then(Value::i64).and_then(|n| u64::try_from(n).ok()) {
        return super::cli_run_wait::run(command_for(&v, command), id, &command[0]);
    }
    let err = command_for(&v, command).exec();
    eprintln!("marspot-peer run: {}: {err}", command[0]);
    127
}

/// The line naming where a run of `model` landed, by the answer `v`:
/// `marspot-peer: MODEL → Pn (LIMIT u%, 7d w%[, stop-at s%][, batch B][, moved from Pm …])`,
/// the model's own limit only where it has one, the stop only where one
/// is in force, `?` for a reading not taken.
pub fn landed_line(model: &str, v: &Value, batch: Option<&str>) -> String {
    let pct = |x: Option<i64>| x.map_or("?".to_string(), |p| format!("{p}%"));
    let mut parts = Vec::new();
    if let Some(limit) = v.get("model_limit") {
        parts.push(format!("{} {}", limit.str_at("label").unwrap_or("?"), pct(limit.get("used").and_then(Value::i64))));
    }
    parts.push(format!("7d {}", pct(v.get("week_used").and_then(Value::i64))));
    parts.extend(v.get("stop_at").and_then(Value::i64).map(|s| format!("stop-at {s}%")));
    parts.extend(batch.map(|b| format!("batch {b}")));
    parts.extend(v.get("moved_from").and_then(Value::i64).map(|m| format!("moved from P{m}, which cannot take it")));
    let profile = v.get("profile").and_then(Value::i64).map_or("P?".to_string(), |n| format!("P{n}"));
    format!("marspot-peer: {model} → {profile} ({})", parts.join(", "))
}

/// The line saying the run went past its account's default stop, and
/// the room left there, where the answer `v` says it did.
pub fn placement_line(v: &Value) -> Option<String> {
    v.str_at("placement").map(|p| format!("marspot-peer: {p}"))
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

#[cfg(test)]
#[path = "cli_run_tests.rs"]
mod tests;
