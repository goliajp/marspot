//! Finding the calls the rules are about in one file's production text.

use super::{EXEMPT, LEFT, STATUSES};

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
/// A status of a std command, unless the line is listed as some other
/// value's (`STATUSES`): a receiver's type cannot be read off the text.
const STATUS: Call<'static> = Call(".status", Args::Empty);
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
];
/// libc's calls of names too common to catch bare: caught qualified,
/// or bare in a file that imports them from a binding crate.
const COMMON: &[&str] = &["system", "daemon"];
/// The binding crates, whose functions of these names are the real ones.
const SYS: &[&str] = &["libc::", "marspot_sys::"];
/// Every name above whose mere mention, a function pointer handed on,
/// counts as a call: (name, an exec).
const NAMED: &[(&str, bool)] = &[
    ("fork", false),
    ("vfork", false),
    ("forkpty", false),
    ("posix_spawn", false),
    ("posix_spawnp", false),
    ("popen", false),
    ("system", false),
    ("daemon", false),
    ("execv", true),
    ("execve", true),
    ("execvp", true),
    ("execvpe", true),
    ("execl", true),
    ("execle", true),
    ("execlp", true),
    ("fexecve", true),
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

/// Byte ranges of the `use` items of `text`.
fn use_items(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut at = 0;
    for line in text.split('\n') {
        let t = strip_attrs(line).1;
        let t = t.strip_prefix("pub(").and_then(|r| r.split_once(") ")).map_or(t, |(_, r)| r);
        let t = t.strip_prefix("pub ").unwrap_or(t);
        if t.starts_with("use ") {
            let start = at + (line.len() - t.len());
            out.push((start, text[start..].find(';').map_or(text.len(), |n| start + n)));
        }
        at += line.len() + 1;
    }
    out
}

/// Whether a `use` item of `text` brings `name` in from a binding crate:
/// by name, in a group, or with a glob.
fn imports(text: &str, uses: &[(usize, usize)], name: &str) -> bool {
    uses.iter().any(|&(a, b)| {
        let u: String = text[a..b].chars().filter(|c| !c.is_whitespace()).collect();
        let path = u.trim_start_matches("use").trim_start_matches("::");
        SYS.iter().any(|p| path.starts_with(p))
            && path.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '*')).any(|t| t == name || t == "*")
    })
}

/// Mentions of `name` that are no call (a function pointer taken or
/// handed on): qualified by a binding crate, or bare in a file that
/// imports it; never inside a `use` item or a definition.
fn mentions(text: &str, name: &str, uses: &[(usize, usize)], bare: bool) -> Vec<usize> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    for (at, _) in text.match_indices(name) {
        let end = at + name.len();
        if end < b.len() && ident(b[end]) || at > 0 && (ident(b[at - 1]) || b[at - 1] == b'.') {
            continue;
        }
        let qualified = SYS.iter().any(|p| text[..at].ends_with(p) && !text[..at - p.len()].bytes().last().is_some_and(|c| ident(c) || c == b':'));
        if !(qualified || bare && !text[..at].ends_with(':')) || text[..at].trim_end().ends_with("fn") {
            continue;
        }
        if b.get(skip_ws(b, end)) == Some(&b'(') || uses.iter().any(|&(a, z)| a <= at && at < z) {
            continue;
        }
        out.push(at);
    }
    out
}

/// `line` less the attributes written at its start, and those attributes.
fn strip_attrs(line: &str) -> (Vec<&str>, &str) {
    let mut t = line.trim_start();
    let mut attrs = Vec::new();
    while t.starts_with("#[") {
        let Some(close) = t.find(']') else { break };
        attrs.push(&t[..=close]);
        t = t[close + 1..].trim_start();
    }
    (attrs, t)
}

fn declares_inline_module(line: &str) -> bool {
    let t = strip_attrs(line).1;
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

/// The line of the inline test module whose attributes start on line
/// `i`: the attribute and the declaration on one line, or the
/// declaration after attribute lines.
fn test_module_at(lines: &[&str], i: usize) -> Option<usize> {
    let (attrs, rest) = strip_attrs(lines[i]);
    if !attrs.iter().any(|a| test_attr(a)) {
        return None;
    }
    if !rest.is_empty() {
        return declares_inline_module(lines[i]).then_some(i);
    }
    let d = lines[i + 1..].iter().position(|l| !l.trim_start().starts_with("#[")).map(|k| i + 1 + k)?;
    declares_inline_module(lines[d]).then_some(d)
}

/// `text` with every inline test module and every comment line blanked,
/// line numbers kept.  A test module in a file of its own hides nothing
/// here; the file is left out where it is found.
pub fn production(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut starts = Vec::with_capacity(lines.len());
    let mut at = 0;
    for l in &lines {
        starts.push(at);
        at += l.len() + 1;
    }
    let mut out: Vec<&str> = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        if let Some(d) = test_module_at(&lines, i) {
            let open = starts[d] + lines[d].find('{').unwrap_or(0);
            let close = super::lex::block_end(text, open);
            let end = text[..close.min(text.len())].matches('\n').count();
            out.extend(std::iter::repeat_n("", end + 1 - i));
            i = end + 1;
            continue;
        }
        out.push(if lines[i].trim_start().starts_with("//") { "" } else { lines[i] });
        i += 1;
    }
    let mut joined = out.join("\n");
    if !joined.ends_with('\n') {
        joined.push('\n');
    }
    joined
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
        for c in SPAWNS {
            hits.extend(calls(text, c).into_iter().map(|at| (at, "a child started outside marspot_term::launch")));
        }
        hits.extend(text.match_indices("Stdio::").map(|(at, _)| (at, "a child started outside marspot_term::launch")));
        let other = |at: usize| STATUSES.iter().any(|(f, l, _)| *f == rel && *l == line_of(text, at).1);
        let status = calls(text, &STATUS).into_iter().filter(|&at| !other(at));
        hits.extend(status.map(|at| (at, "a command's status outside marspot_term::launch (another value's: list it in STATUSES)")));
    }
    const FORK: &str = "a fork, or a child started outside marspot_term::launch";
    for c in FORKS {
        hits.extend(calls(text, c).into_iter().map(|at| (at, FORK)));
    }
    let uses = use_items(text);
    for name in COMMON {
        let imported = imports(text, &uses, name);
        let real = |at: &usize| imported || SYS.iter().any(|p| text[..*at].ends_with(p));
        hits.extend(calls(text, &Call(name, Args::Any)).into_iter().filter(real).map(|at| (at, FORK)));
    }
    let ranges = locked_ranges(rel, text);
    let inside = |at: usize| ranges.iter().any(|&(a, b)| a < at && at < b);
    for c in EXECS {
        hits.extend(calls(text, c).into_iter().filter(|&at| !inside(at)).map(|at| (at, "an exec outside exec_lock")));
    }
    for &(name, exec) in NAMED {
        let found = mentions(text, name, &uses, imports(text, &uses, name)).into_iter();
        match exec {
            true => hits.extend(found.filter(|&at| !inside(at)).map(|at| (at, "an exec outside exec_lock, by a pointer"))),
            false => hits.extend(found.map(|at| (at, "a fork or a libc spawn, by a pointer"))),
        }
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
