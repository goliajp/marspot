//! marspot-mail — the message process the shell starts: the one writer
//! of the record of messages between panes (`marspot_peer::mail::run`).
//!
//! ```text
//! marspot-mail <dir> <shell pid>
//! marspot-mail relay <inbox> <upstream> <send> [<agent pid>]
//! ```
//!
//! `relay` is how it starts the inboxes it keeps across the shell's
//! updates: it runs itself, so a relay is always of its own build.
//! Kept apart from `marspot-peer`, which agent sessions run for every
//! hook and tool call and which stays small for it.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["relay", public, upstream, send] => relay(public, upstream, send, None),
        ["relay", public, upstream, send, agent] => relay(public, upstream, send, Some(agent)),
        [dir, parent] if dir != "relay" => mail(dir, parent),
        _ => Err("usage: marspot-mail <dir> <shell pid> | marspot-mail relay <inbox> <upstream> <send> [<agent pid>]".to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(m) => {
            eprintln!("marspot-mail: {m}");
            ExitCode::FAILURE
        }
    }
}

fn relay(public: &str, upstream: &str, send: &str, agent: Option<&str>) -> Result<(), String> {
    let agent = match agent {
        None => None,
        Some(a) => Some(a.parse::<i32>().ok().filter(|p| *p > 0).ok_or(format!("relay: {a:?} is not a pid"))?),
    };
    marspot_peer::relay::run(public.as_ref(), upstream.as_ref(), send.as_ref(), agent).map_err(|e| format!("relay: {e}"))
}

fn mail(dir: &str, parent: &str) -> Result<(), String> {
    let parent: i32 = parent.parse().map_err(|_| format!("{parent:?} is not a pid"))?;
    marspot_term::logx::init("mail");
    // the tests' shorter wait for a new image's hello
    let wait = std::env::var("MARSPOT_TEST_MAIL_HELLO_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .map_or(marspot_peer::mail::run::HELLO_WAIT, std::time::Duration::from_millis);
    let end = marspot_peer::mail::run::run(std::path::Path::new(dir), parent, wait).map_err(|e| format!("{e}"))?;
    eprintln!("marspot-mail: ended: {end:?}");
    Ok(())
}
