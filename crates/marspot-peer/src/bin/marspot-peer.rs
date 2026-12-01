//! marspot-peer — send a message from a Codex session to any other
//! agent session on this machine, over the recipient's inbox socket.
//!
//! ```text
//! marspot-peer list
//! marspot-peer whoami
//! marspot-peer send [--now] [--from NAME] <name | uds:address> <text… | - | -- TEXT…>
//! marspot-peer mcp [--client-timeout-s N]
//! marspot-peer relay <inbox> <upstream> <send> [<agent pid>]
//! marspot-peer mail <dir> <shell pid>
//! marspot-peer claude-hook
//! marspot-peer gemini-hook
//! marspot-peer kimi-hook
//! marspot-peer pane …
//! marspot-peer helper …
//! marspot-peer procs …
//! marspot-peer reset …
//! ```
//!
//! On the command line the sender is the Codex session this runs
//! under, found by `CODEX_THREAD_ID` (Codex sets it for every command
//! it runs).  `--from` is for a sender outside every session (a
//! scheduled job): recipients see it as `external:NAME`.  `mcp` serves the same over stdio as MCP tools, where each
//! call names its thread instead.  `relay` is started by marspot, one
//! per Codex session (see `marspot_peer::relay`).  `claude-hook` is the
//! Claude Code hook that lets a Claude session use pane names
//! (`marspot_peer::claude_hook`).  `gemini-hook` is the Gemini CLI hook
//! that hands a Gemini session its waiting messages
//! (`marspot_peer::gemini_hook`), and `kimi-hook` the same for Kimi
//! Code (`marspot_peer::kimi_hook`).  `mail` is the message process
//! the shell starts (`marspot_peer::mail::run`).

use std::io::Read;
use std::process::ExitCode;

use marspot_peer::bound;
use marspot_peer::control::cli_args;
use marspot_peer::control::cli_top::{self, Top};
use marspot_peer::external;
use marspot_peer::frame::Priority;
use marspot_peer::peers;
use marspot_peer::proc;
use marspot_peer::registry::Entry;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let top = match cli_top::parse(&args) {
        Ok(top) => top,
        Err(stop) => return ExitCode::from(cli_args::report(stop, "marspot-peer", cli_top::USAGE, cli_top::USAGE_CODE)),
    };
    let result = match top {
        Top::Control("pane", rest) => return ExitCode::from(marspot_peer::control::cli::main(&rest)),
        Top::Control("helper", rest) => return ExitCode::from(marspot_peer::control::cli_helper::main(&rest)),
        Top::Control("reset", rest) => return ExitCode::from(marspot_peer::control::cli_reset::main(&rest)),
        Top::Control("run", rest) => return ExitCode::from(marspot_peer::control::cli_run::main(&rest)),
        Top::Control(_, rest) => return ExitCode::from(marspot_peer::control::cli_proc::main(&rest)),
        Top::List => list(),
        Top::Whoami => whoami(),
        Top::Send { now, from, to, words, stdin } => send(now, from.as_deref(), &to, &words, stdin),
        Top::Mcp { client_timeout_s, ignored } => {
            if !ignored.is_empty() {
                eprintln!("marspot-peer mcp: ignoring {ignored:?}; serving as usual");
            }
            // the tool-call deadline marspot wrote into this client's own
            // config, when it wrote one
            let configured = client_timeout_s.and_then(|n| match n.parse() {
                Ok(s) => Some(s),
                Err(e) => {
                    eprintln!("marspot-peer mcp: --client-timeout-s {n:?}: {e}; using the client's default deadline");
                    None
                }
            });
            let server = marspot_peer::mcp::Server::new(configured);
            marspot_peer::mcp::serve(server, std::io::stdin().lock(), std::io::stdout());
            Ok(())
        }
        Top::ClaudeHook => {
            // a hook that fails must not get in the session's way: no
            // answer leaves the call as it was
            if let Some(out) = hook_input().and_then(|input| marspot_peer::claude_hook::answer(&input)) {
                hook_print(&out);
            }
            Ok(())
        }
        Top::GeminiHook => {
            // the same rule: whatever goes wrong here, the user's turn
            // goes on as if the hook were not installed
            if let Some(out) = hook_input().and_then(|input| marspot_peer::gemini_hook::answer(&input)) {
                hook_print(&out);
            }
            Ok(())
        }
        Top::KimiHook => {
            use marspot_peer::kimi_hook::Answer;
            let answer = hook_input().map_or(Answer::Nothing, |input| marspot_peer::kimi_hook::answer(&input));
            match answer {
                Answer::Nothing => {}
                Answer::Context(text) => hook_print(&text),
                // exit 2 is how a Stop hook keeps the turn going
                Answer::Continue(text) => {
                    eprintln!("{text}");
                    return ExitCode::from(2);
                }
            }
            Ok(())
        }
        Top::Mail { dir, parent } => mail(&dir, &parent),
        Top::Relay { public, upstream, send, agent } => {
            match agent.map(|a| a.parse::<i32>().ok().filter(|p| *p > 0).ok_or(a)).transpose() {
                Ok(agent) => marspot_peer::relay::run(public.as_ref(), upstream.as_ref(), send.as_ref(), agent).map_err(|e| Fail(1, format!("relay: {e}"))),
                Err(a) => Err(Fail(1, format!("relay: {a:?} is not a pid"))),
            }
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(Fail(code, m)) => {
            eprintln!("marspot-peer: {m}");
            ExitCode::from(code)
        }
    }
}

struct Fail(u8, String);

/// What an agent hands its hook on stdin, read up to the longest line
/// the message process takes; None past that or when it is not text.
fn hook_input() -> Option<String> {
    let limit = marspot_peer::frame::MAX_LINE as u64;
    let mut input = String::new();
    std::io::stdin().take(limit + 1).read_to_string(&mut input).ok()?;
    (input.len() as u64 <= limit).then_some(input)
}

/// The hook's answer on stdout; an agent that stopped reading is not
/// an error of the hook's.
fn hook_print(out: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stdout(), "{out}");
}

fn me(entries: &[Entry]) -> Result<&Entry, Fail> {
    let Ok(thread) = std::env::var("CODEX_THREAD_ID") else {
        return Err(Fail(2, "not running inside a Codex session (CODEX_THREAD_ID is not set)".into()));
    };
    peers::me_by_thread(entries, &thread).map_err(|m| Fail(2, m))
}

fn list() -> Result<(), Fail> {
    let entries = peers::live_entries();
    let panes = marspot_peer::panes::live(&entries);
    let me = me(&entries).ok();
    print!("{}", peers::listing(&entries, &panes, me, now_ms()));
    Ok(())
}

fn whoami() -> Result<(), Fail> {
    let entries = peers::live_entries();
    let e = me(&entries)?;
    // a session in a pane answers at the pane's address, which outlives it
    let panes = marspot_peer::panes::live(&entries);
    let at = marspot_peer::panes::of_pid(&panes, e.pid).and_then(|p| p.address.as_deref()).or(e.socket.as_deref());
    println!("{}\tuds:{}", e.name.as_deref().unwrap_or("?"), at.unwrap_or_default());
    Ok(())
}

fn send(now: bool, from: Option<&str>, to: &str, words: &[String], stdin: bool) -> Result<(), Fail> {
    let priority = if now { Priority::Now } else { Priority::Next };
    let body = if stdin {
        let mut s = String::new();
        if std::io::stdin().read_to_string(&mut s).is_err() {
            return Err(Fail(1, "stdin is not UTF-8 text".into()));
        }
        s.trim_end_matches('\n').to_string()
    } else {
        words.join(" ")
    };
    if let Some(name) = from {
        let entries = peers::live_entries();
        let panes = marspot_peer::panes::live(&entries);
        let around = external::session_around(&entries, std::process::id() as i32, proc::ppid, |k| std::env::var_os(k).is_some());
        let sent = external::send(name, around, &entries, &panes, to, &body, priority).map_err(|m| Fail(3, m))?;
        return report(&sent);
    }
    if let Some(thread) = std::env::var_os("CODEX_THREAD_ID") {
        let found = || me(&peers::live_entries()).is_ok();
        let waiter = bound::Waiter::new(marspot_peer::control::socket_path(), bound::LIMIT);
        waiter.until(&thread.to_string_lossy(), &marspot_peer::registry::default_dirs(), &Default::default(), found);
    }
    let entries = peers::live_entries();
    let panes = marspot_peer::panes::live(&entries);
    let me = me(&entries).map_err(|Fail(c, m)| Fail(c, format!("{m}; from outside every agent session, send with --from NAME")))?;
    let sent = peers::send(me, &entries, &panes, to, &body, priority, false).map_err(|m| Fail(3, m))?;
    report(&sent)
}

fn report(sent: &peers::Sent) -> Result<(), Fail> {
    println!("sent {} to {}", sent.msg_id, sent.to);
    if let Some(note) = &sent.note {
        println!("{note}");
    }
    Ok(())
}

fn mail(dir: &str, parent: &str) -> Result<(), Fail> {
    let parent: i32 = parent.parse().map_err(|_| Fail(1, format!("mail: {parent:?} is not a pid")))?;
    marspot_term::logx::init("mail");
    // the tests' shorter wait for a new image's hello
    let wait = std::env::var("MARSPOT_TEST_MAIL_HELLO_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .map_or(marspot_peer::mail::run::HELLO_WAIT, std::time::Duration::from_millis);
    let end = marspot_peer::mail::run::run(std::path::Path::new(dir), parent, wait).map_err(|e| Fail(1, format!("mail: {e}")))?;
    eprintln!("marspot-peer mail: ended: {end:?}");
    Ok(())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}
