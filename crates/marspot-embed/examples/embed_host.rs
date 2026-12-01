//! A generic host for the library, driven line by line on stdin, that
//! prints every event and every answer on stdout.  The tests run it as
//! the host process, so they can kill it like any host.
//!
//! Usage: embed_host <host-name> <state-root> <session-binary>
//!
//! Commands, one a line:
//!   start <name> <cwd> <profile|auto> <resident 0|1> <class p|b>[,opt…] [args…]
//!     opt: `via` (inbound through the host), `ro` / `noctl` (control
//!     read-only / none), `nomcp` (no marspot MCP server)
//!   say <id> <next|now|idle> <tag|-> <text…>
//!   end <id>
//!   sessions
//!   helper <host|parent session id> <cwd> <tag|-> <task…>
//!   helpero <opt[,opt…]|-> <host|parent session id> <cwd> <tag|-> <task…>
//!   helperb <budget ms> <host|parent session id> <cwd> <tag|-> <task…>
//!   helpers
//!   hstop <id>
//!   send <to> <text…>
//!   close
//! Answers: `ok <command> …` or `err <command> <message>`; events:
//! `event <debug form>`.  `EMBED_HOST_LIMITS=<sessions>,<helpers
//! running>,<helpers queued>` sets limits other than the defaults.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use marspot_embed::{
    AccountChoice, Agent, Class, Config, Control, Embed, HelperId, HelperSpec, HostName, Inbound, Limits, Parent, SessionBinary, SessionId,
    SessionName, SessionSpec, When,
};

fn say(line: &str) {
    let out = std::io::stdout();
    let mut out = out.lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

/// marspot_mcp, inbound, control from words like `via,ro`.
fn reach(opts: &[&str]) -> (bool, Inbound, Control) {
    let has = |o: &str| opts.contains(&o);
    let control = if has("noctl") {
        Control::None
    } else if has("ro") {
        Control::ReadOnly
    } else {
        Control::Full
    };
    (!has("nomcp"), if has("via") { Inbound::ViaHost } else { Inbound::Direct }, control)
}

fn start(e: &Embed, w: &[&str]) -> Result<String, String> {
    let [name, cwd, account, resident, class, rest @ ..] = w else { return Err("start needs 5 words".into()) };
    let mut class_opts = class.split(',');
    let class = class_opts.next().unwrap_or("p");
    let (marspot_mcp, inbound, control) = reach(&class_opts.collect::<Vec<_>>());
    let spec = SessionSpec {
        name: SessionName::new(name).map_err(|e| e.to_string())?,
        agent: Agent::Claude,
        model: None,
        account: match *account {
            "auto" => AccountChoice::Auto,
            n => AccountChoice::Profile(n.parse().map_err(|_| "bad profile")?),
        },
        cwd: PathBuf::from(cwd),
        args: rest.iter().map(|s| s.to_string()).collect(),
        class: if class == "b" { Class::Bypass } else { Class::Prompting },
        resident: *resident == "1",
        marspot_mcp,
        inbound,
        control,
    };
    e.start(spec).map(|id| id.0.to_string()).map_err(|e| e.to_string())
}

fn say_to(e: &Embed, w: &[&str]) -> Result<String, String> {
    let [id, when, tag, text @ ..] = w else { return Err("say needs 4 words".into()) };
    let when = match *when {
        "now" => When::Now,
        "idle" => When::IfIdle,
        _ => When::Next,
    };
    let tag = (*tag != "-").then(|| tag.to_string());
    let id = SessionId(id.parse().map_err(|_| "bad id")?);
    e.say(id, &text.join(" "), when, tag).map(|t| t.0.to_string()).map_err(|e| e.to_string())
}

fn helper(e: &Embed, w: &[&str], budget: Option<Duration>, opts: &[&str]) -> Result<String, String> {
    let [parent, cwd, tag, task @ ..] = w else { return Err("helper needs 4 words".into()) };
    let (marspot_mcp, inbound, control) = reach(opts);
    let spec = HelperSpec {
        parent: match *parent {
            "host" => Parent::Host,
            n => Parent::Session(SessionId(n.parse().map_err(|_| "bad parent")?)),
        },
        agent: Agent::Claude,
        model: "m1".into(),
        account: AccountChoice::Profile(1),
        task: task.join(" "),
        cwd: PathBuf::from(cwd),
        class: None,
        stop_at: None,
        resume: None,
        title: None,
        budget,
        tag: (*tag != "-").then(|| tag.to_string()),
        args: Vec::new(),
        marspot_mcp,
        inbound,
        control,
    };
    e.helper_start(spec).map(|h| h.0.to_string()).map_err(|e| e.to_string())
}

fn run(e: &Embed, cmd: &str, w: &[&str]) -> Result<String, String> {
    match cmd {
        "helper" => helper(e, w, None, &[]),
        "helpero" => {
            let [opts, rest @ ..] = w else { return Err("helpero needs 5 words".into()) };
            helper(e, rest, None, &opts.split(',').collect::<Vec<_>>())
        }
        "helperb" => {
            let [ms, rest @ ..] = w else { return Err("helperb needs 5 words".into()) };
            helper(e, rest, Some(Duration::from_millis(ms.parse().map_err(|_| "bad budget")?)), &[])
        }
        "send" => {
            let [to, text @ ..] = w else { return Err("send needs 2 words".into()) };
            e.send(to, &text.join(" ")).map(|()| String::new()).map_err(|e| e.to_string())
        }
        "helpers" => Ok(e.helpers().iter().map(|h| format!("{}:{:?}:{:?}", h.id.0, h.parent, h.state)).collect::<Vec<_>>().join(";")),
        "hstop" => {
            let id = HelperId(w.first().and_then(|s| s.parse().ok()).ok_or("bad id")?);
            e.helper_stop(id).map(|()| String::new()).map_err(|e| e.to_string())
        }
        "start" => start(e, w),
        "say" => say_to(e, w),
        "end" => {
            let id = SessionId(w.first().and_then(|s| s.parse().ok()).ok_or("bad id")?);
            e.end(id).map(|()| String::new()).map_err(|e| e.to_string())
        }
        "sessions" => Ok(e
            .sessions()
            .iter()
            .map(|s| format!("{}:{}:{:?}:{}", s.id.0, s.name.as_str(), s.state, s.conversation.as_deref().unwrap_or("")))
            .collect::<Vec<_>>()
            .join(";")),
        _ => Err(format!("unknown command {cmd}")),
    }
}

/// Print every event; waits in short steps only so `close` can take
/// the host back.
fn print_events(e: Arc<Embed>, quit: Arc<AtomicBool>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        while !quit.load(Ordering::Acquire) {
            if let Some(x) = e.events().next(Some(Duration::from_millis(200))) {
                say(&format!("event {x:?}"));
            }
        }
    })
}

fn limits() -> Limits {
    let Ok(v) = std::env::var("EMBED_HOST_LIMITS") else { return Limits::default() };
    let n: Vec<u32> = v.split(',').map(|x| x.parse().expect("a number")).collect();
    Limits { sessions: n[0], helpers_running: n[1], helpers_queued: n[2], ..Limits::default() }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let [_, host, root, bin] = a.as_slice() else {
        eprintln!("usage: embed_host <host-name> <state-root> <session-binary>");
        std::process::exit(2);
    };
    let cfg = Config {
        host: HostName::new(host).expect("a host name"),
        state_root: PathBuf::from(root),
        accounts_root: None,
        session_binary: SessionBinary::Fixed(PathBuf::from(bin)),
        limits: limits(),
    };
    let e = match Embed::open(cfg) {
        Ok(e) => Arc::new(e),
        Err(err) => {
            say(&format!("err open {err}"));
            std::process::exit(1);
        }
    };
    say(&format!("ok open {}", std::process::id()));
    let quit = Arc::new(AtomicBool::new(false));
    let printer = print_events(Arc::clone(&e), Arc::clone(&quit));
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let w: Vec<&str> = line.split_whitespace().collect();
        let Some((cmd, rest)) = w.split_first() else { continue };
        if *cmd == "close" {
            break;
        }
        match run(&e, cmd, rest) {
            Ok(v) => say(&format!("ok {cmd} {v}")),
            Err(m) => say(&format!("err {cmd} {m}")),
        }
    }
    quit.store(true, Ordering::Release);
    let _ = printer.join();
    let e = Arc::try_unwrap(e).ok().expect("the printer let go");
    match e.close() {
        Ok(()) => say("ok close"),
        Err(m) => say(&format!("err close {m}")),
    }
}
