//! Finding the calls the rules are about in one file's production text.

use super::{EXEMPT, LEFT};

/// What the rules ask of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Code of a process of the product: every rule.
    Product,
    /// A build script, an example or a bench: a program of one thread
    /// that is no part of the product, run by hand or by cargo.  std's
    /// `Command` is fine there (it posix_spawns); what makes std fork,
    /// a fork, a spawn outside std and an exec are not.
    Tool,
}

/// What a call's parentheses must hold.
#[derive(Clone, Copy)]
pub enum Args {
    Empty,
    Any,
    NonEmpty,
}

/// `name` as a whole identifier path (a method when it starts with `.`),
/// then `(`, whitespace allowed before and inside it.
pub struct Call<'a>(pub &'a str, pub Args);

/// Starting a child, anywhere but `marspot_term::launch`.
const SPAWNS: &[Call<'static>] = &[
    Call(".spawn", Args::Empty),
    Call(".output", Args::Empty),
    Call("Command::spawn", Args::Any),
    Call("Command::output", Args::Any),
    Call("Command::status", Args::Any),
];
/// `.status()` is a std command's only in a file that names `Command`
/// (elsewhere it is an HTTP or a Metal command buffer status).
const COMMAND_STATUS: Call<'static> = Call(".status", Args::Empty);
/// A fork, what makes std fork instead of posix_spawn, or a child
/// started by libc instead of std or the launcher.
const FORKS: &[Call<'static>] = &[
    Call(".pre_exec", Args::Any),
    Call(".uid", Args::NonEmpty),
    Call(".gid", Args::NonEmpty),
    Call(".groups", Args::NonEmpty),
    Call(".chroot", Args::NonEmpty),
    Call("fork", Args::Any),
    Call("vfork", Args::Any),
    Call("forkpty", Args::Any),
    Call("posix_spawn", Args::Any),
    Call("posix_spawnp", Args::Any),
    Call("popen", Args::Any),
    Call("libc::system", Args::Any),
    Call("marspot_sys::system", Args::Any),
    Call("libc::daemon", Args::Any),
    Call("marspot_sys::daemon", Args::Any),
];
/// Execs: of this image, inside an `exec_lock` call; any other, nowhere.
const EXECS: &[Call<'static>] = &[
    Call(".exec", Args::Empty),
    Call("CommandExt::exec", Args::Any),
    Call("execv", Args::Any),
    Call("execve", Args::Any),
    Call("execvp", Args::Any),
    Call("execvpe", Args::Any),
    Call("execl", Args::Any),
    Call("execle", Args::Any),
    Call("execlp", Args::Any),
    Call("fexecve", Args::Any),
];
/// Where the exec-lock rules apply too (a prefix of the path); the core,
/// which never replaces its image, is left out.
const LOCK_ROOTS: &[&str] = &[
    "src/",
    "crates/marspot-term/src",
    "crates/marspot-session/src",
    "crates/marspot-peer/src",
    "crates/marspot-proc/src",
    "crates/marspot-agent/src",
    "crates/marspot-adapters/src",
    "crates/marspot-accounts/src",
    "crates/marspot-usage-claude/src",
];
/// Accepting: through `exec_lock::accept` / `exec_lock::incoming` only.
const ACCEPTS: &[Call<'static>] = &[Call(".accept", Args::Empty), Call(".incoming", Args::Empty)];
/// Creations that must sit inside an `exec_lock` call.
const LOCKED: &[&str] = &["UnixStream::pair", "UnixDatagram::"];
const LOCKED_CALLS: &[&str] = &[
    "UnixStream::connect",
    "UnixListener::bind",
    "TcpStream::connect",
    "TcpListener::bind",
    "UdpSocket::bind",
    "io::pipe",
];
const RAW: &[&str] = &["socket", "socketpair", "pipe", "openpty", "dup", "accept"];
const LOCKS: &[&str] = &["exec_lock::creating(", "exec_lock::replacing("];

fn ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn skip_ws(b: &[u8], mut k: usize) -> usize {
    while k < b.len() && b[k].is_ascii_whitespace() {
        k += 1;
    }
    k
}

/// Byte offsets in `text` of every call `c`.  Not a call: the name
/// inside a longer identifier, a method of that name where a function
/// is meant, a definition (`fn fork(`).
pub fn calls(text: &str, c: &Call) -> Vec<usize> {
    let b = text.as_bytes();
    let method = c.0.starts_with('.');
    let mut out = Vec::new();
    for (at, _) in text.match_indices(c.0) {
        let end = at + c.0.len();
        if end < b.len() && ident(b[end]) {
            continue;
        }
        if !method && at > 0 && (ident(b[at - 1]) || b[at - 1] == b'.') {
            continue;
        }
        let before = text[..at].trim_end();
        if !method && before.ends_with("fn") && !before[..before.len() - 2].bytes().last().is_some_and(ident) {
            continue;
        }
        let open = skip_ws(b, end);
        if b.get(open) != Some(&b'(') {
            continue;
        }
        let empty = b.get(skip_ws(b, open + 1)) == Some(&b')');
        if matches!((c.1, empty), (Args::Empty, false) | (Args::NonEmpty, true)) {
            continue;
        }
        out.push(at);
    }
    out
}

/// Whether `text` names `Command` as a whole identifier.
fn names_command(text: &str) -> bool {
    let b = text.as_bytes();
    text.match_indices("Command").any(|(i, t)| {
        !(i > 0 && ident(b[i - 1])) && !b.get(i + t.len()).is_some_and(|&c| ident(c))
    })
}

fn declares_inline_module(line: &str) -> bool {
    let t = line.trim_start();
    let t = match t.strip_prefix("pub(") {
        Some(rest) => rest.split_once(") ").map_or(t, |(_, r)| r),
        None => t.strip_prefix("pub ").unwrap_or(t),
    };
    t.starts_with("mod ") && t.trim_end().ends_with('{')
}

/// Whether an attribute line keeps what follows to tests.
pub fn test_attr(line: &str) -> bool {
    let t: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    t.starts_with("#[cfg(test)]") || t.starts_with("#[cfg(all(test,")
}

/// `text` with every inline test module and every comment line blanked,
/// line numbers kept.  A test module in a file of its own hides nothing
/// here; the file is left out where it is found.
pub fn production(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<&str> = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        let attr = test_attr(lines[i]);
        let decl = lines[i + 1..].iter().position(|l| !l.trim_start().starts_with("#[")).map(|k| i + 1 + k);
        if let Some(d) = decl.filter(|&d| attr && declares_inline_module(lines[d])) {
            let mut depth = 0i32;
            let mut end = d;
            for (k, l) in lines.iter().enumerate().skip(d) {
                depth += l.matches('{').count() as i32 - l.matches('}').count() as i32;
                end = k;
                if depth <= 0 {
                    break;
                }
            }
            out.extend(std::iter::repeat_n("", end + 1 - i));
            i = end + 1;
            continue;
        }
        out.push(if lines[i].trim_start().starts_with("//") { "" } else { lines[i] });
        i += 1;
    }
    out.iter().map(|l| format!("{l}\n")).collect()
}

/// Byte ranges of the arguments of every `exec_lock` call in `text`.
fn locked_ranges(rel: &str, text: &str) -> Vec<(usize, usize)> {
    let b = text.as_bytes();
    let mut starts: Vec<usize> = LOCKS.iter().flat_map(|t| text.match_indices(t).map(|(i, t)| i + t.len() - 1)).collect();
    if rel == "crates/marspot-term/src/exec_lock.rs" {
        for t in ["creating(", "replacing("] {
            let bare = |i: usize| i > 0 && !(ident(b[i - 1]) || b[i - 1] == b':');
            starts.extend(text.match_indices(t).filter(|(i, _)| bare(*i)).map(|(i, t)| i + t.len() - 1));
        }
    }
    starts
        .into_iter()
        .map(|open| {
            let (mut depth, mut k, mut in_str) = (0i32, open, false);
            while k < b.len() {
                match b[k] {
                    b'\\' if in_str => k += 1,
                    b'"' => in_str = !in_str,
                    b'(' if !in_str => depth += 1,
                    b')' if !in_str => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                k += 1;
            }
            (open, k)
        })
        .collect()
}

fn line_of(text: &str, at: usize) -> (usize, &str) {
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let end = text[at..].find('\n').map_or(text.len(), |i| at + i);
    (text[..at].matches('\n').count() + 1, text[start..end].trim())
}

/// What in `text`, the production part of `rel`, breaks the rules of
/// `scope`, one entry per call site.
pub fn violations(rel: &str, text: &str, scope: Scope) -> Vec<String> {
    if EXEMPT.iter().any(|(f, _)| *f == rel) {
        return Vec::new();
    }
    let mut hits: Vec<(usize, &str)> = Vec::new();
    if scope == Scope::Product {
        let status = names_command(text).then_some(&COMMAND_STATUS);
        for c in SPAWNS.iter().chain(status) {
            hits.extend(calls(text, c).into_iter().map(|at| (at, "a child started outside marspot_term::launch")));
        }
        hits.extend(text.match_indices("Stdio::").map(|(at, _)| (at, "a child started outside marspot_term::launch")));
    }
    for c in FORKS {
        hits.extend(calls(text, c).into_iter().map(|at| (at, "a fork, or a child started outside marspot_term::launch")));
    }
    let ranges = locked_ranges(rel, text);
    let inside = |at: usize| ranges.iter().any(|&(a, b)| a < at && at < b);
    for c in EXECS {
        hits.extend(calls(text, c).into_iter().filter(|&at| !inside(at)).map(|at| (at, "an exec outside exec_lock")));
    }
    let locking = scope == Scope::Product && LOCK_ROOTS.iter().any(|r| rel.starts_with(r)) && !rel.starts_with("src/bin/marspot-core");
    if locking {
        for c in ACCEPTS {
            hits.extend(calls(text, c).into_iter().map(|at| (at, "an accept outside exec_lock")));
        }
        let raw: Vec<String> = RAW.iter().flat_map(|c| ["libc::", "marspot_sys::"].map(|p| format!("{p}{c}"))).collect();
        let named = LOCKED_CALLS.iter().copied().chain(raw.iter().map(String::as_str));
        let mut at: Vec<usize> = named.flat_map(|n| calls(text, &Call(n, Args::Any))).collect();
        at.extend(LOCKED.iter().flat_map(|t| text.match_indices(t).map(|(i, _)| i)));
        hits.extend(at.into_iter().filter(|&a| !inside(a)).map(|a| (a, "a two-step creation outside exec_lock")));
    }
    let mut out: Vec<String> = hits
        .into_iter()
        .filter_map(|(at, what)| {
            let (n, line) = line_of(text, at);
            (!LEFT.iter().any(|(f, l, _)| *f == rel && *l == line)).then(|| format!("{rel}:{n}: {what}: {line}"))
        })
        .collect();
    if locking {
        let lines: Vec<&str> = text.lines().collect();
        for (i, l) in lines.iter().enumerate() {
            if ["libc::open(", "marspot_sys::open(", "libc::openat(", "marspot_sys::openat("].iter().any(|t| l.contains(t))
                && !lines[i.saturating_sub(4)..=i].iter().any(|l| l.contains("O_CLOEXEC"))
            {
                out.push(format!("{rel}:{}: open without O_CLOEXEC", i + 1));
            }
        }
    }
    out
}
