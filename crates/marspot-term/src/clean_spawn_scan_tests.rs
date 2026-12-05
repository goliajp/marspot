//! In the shell, the session and the libraries they link: every child is
//! started through `clean_spawn`, and every exec of this image, two-step
//! descriptor creation and accept runs under `exec_lock`. Checked per
//! call site. The core binary and `crates/marspot-embed` are not covered.

use std::path::{Path, PathBuf};

const ROOTS: &[&str] = &[
    "src",
    "crates/marspot-term/src",
    "crates/marspot-session/src",
    "crates/marspot-peer/src",
    "crates/marspot-proc/src",
    "crates/marspot-agent/src",
    "crates/marspot-adapters/src",
    "crates/marspot-accounts/src",
    "crates/marspot-usage-claude/src",
];

/// Files the rules do not apply to, and why.
const EXEMPT: &[(&str, &str)] = &[
    ("crates/marspot-term/src/clean_spawn.rs", "the spawn wrappers themselves"),
    ("crates/marspot-term/src/fd_window.rs", "the test probe, built for tests only"),
    ("crates/marspot-term/src/test_env.rs", "spawns for tests only"),
    ("crates/marspot-peer/src/hook_report.rs", "forks in a hook process that runs one thread"),
    ("src/bin/marspot-shell/plugins/peerbus/fake_daemon.rs", "declared under cfg(test)"),
];

/// Single call sites allowed outside the lock: (file, text of the line, why).
const ALLOW: &[(&str, &str, &str)] = &[
    ("crates/marspot-term/src/uds_path.rs", "return UnixListener::bind(path);", "std bind off macOS, where SOCK_CLOEXEC is atomic"),
    ("crates/marspot-term/src/uds_path.rs", "return UnixStream::connect(path);", "std connect off macOS, where SOCK_CLOEXEC is atomic"),
    (
        "crates/marspot-term/src/exec_lock.rs",
        "let fd = marspot_sys::accept(lfd, std::ptr::null_mut(), std::ptr::null_mut());",
        "accept_marked, called only inside creating",
    ),
];

/// Starting a child: through `clean_spawn` only.
const SPAWNS: &[&str] = &[".spawn()", ".output()", "Command::spawn(", "Command::output(", "Command::status("];
/// The same, in a file that imports std's `Command` (elsewhere
/// `.status()` is an HTTP or a Metal command buffer status).
const COMMAND_SPAWNS: &[&str] = &[".status()"];
/// Accepting: through `exec_lock::accept` / `exec_lock::incoming` only.
const ACCEPTS: &[&str] = &[".accept()", ".incoming()"];
/// Creations and execs that must sit inside an `exec_lock` call.
const LOCKED: &[&str] = &[
    "UnixStream::pair",
    "UnixStream::connect(",
    "UnixListener::bind(",
    "UnixDatagram::",
    "TcpStream::connect(",
    "TcpListener::bind(",
    "UdpSocket::bind(",
    "io::pipe(",
    ".exec()",
    "CommandExt::exec(",
];
const RAW: &[&str] = &[
    "socket(", "socketpair(", "pipe(", "forkpty(", "openpty(", "fork(", "dup(", "accept(", "execv(", "execvp(", "posix_spawn(",
];
const LOCKS: &[&str] = &["exec_lock::creating(", "exec_lock::replacing("];

fn repo() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

fn declares_inline_module(line: &str) -> bool {
    let t = line.trim_start();
    let t = match t.strip_prefix("pub(") {
        Some(rest) => rest.split_once(") ").map_or(t, |(_, r)| r),
        None => t.strip_prefix("pub ").unwrap_or(t),
    };
    t.starts_with("mod ") && t.trim_end().ends_with('{')
}

/// `text` with every inline `#[cfg(test)]` module and every comment line
/// blanked, line numbers kept. A `#[cfg(test)] mod x;` hides nothing.
fn production(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<&str> = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        let attr = lines[i].trim_start().starts_with("#[cfg(test)]");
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
            starts.extend(text.match_indices(t).filter(|(i, _)| *i > 0 && !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_' || b[i - 1] == b':')).map(|(i, t)| i + t.len() - 1));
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

/// What in `text`, the production part of `rel`, skips the rules, one
/// entry per call site.
fn violations(rel: &str, text: &str) -> Vec<String> {
    if EXEMPT.iter().any(|(f, _)| *f == rel) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut flag = |at: usize, what: &str| {
        let (n, line) = line_of(text, at);
        if !ALLOW.iter().any(|(f, l, _)| *f == rel && *l == line) {
            out.push(format!("{rel}:{n}: {what}: {line}"));
        }
    };
    let names_command = text.contains("process::Command")
        || text.match_indices("process::{").any(|(i, _)| text[i..].split_once('}').is_some_and(|(g, _)| g.contains("Command")));
    let spawns = SPAWNS.iter().chain(COMMAND_SPAWNS.iter().filter(|_| names_command));
    for t in spawns {
        for (at, _) in text.match_indices(t) {
            flag(at, "a child started outside clean_spawn");
        }
    }
    for t in ACCEPTS {
        for (at, _) in text.match_indices(t) {
            flag(at, "an accept outside exec_lock");
        }
    }
    let ranges = locked_ranges(rel, text);
    let inside = |at: usize| ranges.iter().any(|&(a, b)| a < at && at < b);
    let raw: Vec<String> = RAW.iter().flat_map(|c| ["libc::", "marspot_sys::"].map(|p| format!("{p}{c}"))).collect();
    for t in LOCKED.iter().copied().chain(raw.iter().map(String::as_str)) {
        for (at, _) in text.match_indices(t).filter(|&(at, _)| !inside(at)) {
            flag(at, "a two-step creation or exec outside exec_lock");
        }
    }
    let lines: Vec<&str> = text.lines().collect();
    for (i, l) in lines.iter().enumerate() {
        if ["libc::open(", "marspot_sys::open(", "libc::openat(", "marspot_sys::openat("].iter().any(|t| l.contains(t))
            && !lines[i.saturating_sub(4)..=i].iter().any(|l| l.contains("O_CLOEXEC"))
        {
            out.push(format!("{rel}:{}: open without O_CLOEXEC", i + 1));
        }
    }
    out
}

fn sources() -> Vec<(String, String)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().into_owned();
            if rel.starts_with("src/bin/marspot-core") {
                continue;
            }
            if p.is_dir() {
                if name != "tests" {
                    walk(root, &p, out);
                }
            } else if name.ends_with(".rs") && !name.contains("tests") {
                out.push((rel, production(&std::fs::read_to_string(&p).unwrap())));
            }
        }
    }
    let root = repo();
    let mut out = Vec::new();
    for r in ROOTS {
        walk(&root, &root.join(r), &mut out);
    }
    out
}

#[test]
fn every_spawn_exec_accept_and_two_step_creation_follows_the_rules() {
    let sources = sources();
    assert!(sources.len() > 400, "found {} sources: looking in the wrong place", sources.len());
    for f in ALLOW.iter().map(|a| a.0).chain(EXEMPT.iter().map(|e| e.0)) {
        assert!(sources.iter().any(|(p, _)| p == f), "{f} moved");
    }
    for (f, line, _) in ALLOW {
        let text = &sources.iter().find(|(p, _)| p == f).unwrap().1;
        assert!(text.lines().any(|l| l.trim() == *line), "{f}: the allowed line `{line}` is gone");
    }
    let found: Vec<String> = sources.iter().flat_map(|(p, t)| violations(p, t)).collect();
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn the_scan_catches_each_kind_per_call_site() {
    let one = |src: &str| violations("a.rs", &production(src)).len();
    // a by-value command from a grouped import
    assert_eq!(one("use std::process::{Command, Stdio};\nfn f(mut cmd: Command) { cmd.spawn(); }\n"), 1);
    assert_eq!(one("use std::process::{Command};\nfn f(cmd: Command) { let mut c = cmd; c.status(); }\n"), 1);
    assert_eq!(one("fn f(c: &mut std::process::Command) { c.output(); }\n"), 1);
    assert_eq!(one("fn f(r: &MTLCommandBuffer) -> u16 { r.status() }\n"), 0, "a status that is no std command's");
    assert_eq!(one("fn f(c: &mut Command) { clean_spawn::spawn(c); c.clean_output(); }\n"), 0);
    assert_eq!(one("fn f(l: &UnixListener) { l.accept(); for c in l.incoming() {} }\n"), 2);
    assert_eq!(one("fn f(l: &UnixListener) { exec_lock::accept(l); for c in exec_lock::incoming(l) {} }\n"), 0);
    assert_eq!(one("fn f() { unsafe { libc::pipe(p) }; }\n"), 1);
    assert_eq!(one("fn f() { exec_lock::creating(|| unsafe { libc::pipe(p) }); }\n"), 0);
    // one site inside the lock does not cover another outside it
    assert_eq!(one("fn f() { exec_lock::creating(|| unsafe { libc::pipe(p) }); unsafe { libc::pipe(q) }; }\n"), 1);
    assert_eq!(one("fn f() { exec_lock::creating(|| g(\")\")); let s = UnixStream::pair(); }\n"), 1);
    assert_eq!(one("fn f(c: &mut Command) { c.exec(); }\n"), 1);
    assert_eq!(one("fn f(c: &mut Command) { exec_lock::replacing(|| c.exec()); }\n"), 0);
    assert_eq!(one("fn f() { libc::open(p, libc::O_RDWR) }\n"), 1);
    // an inline test module is not production; a test module in a file of its own hides nothing
    for m in ["mod tests {", "pub(crate) mod tests {", "pub(super) mod testkey {"] {
        assert_eq!(one(&format!("fn g() {{}}\n#[cfg(test)]\n{m}\n    fn h() {{ libc::pipe(p); }}\n}}\n")), 0, "{m}");
    }
    assert_eq!(one("#[cfg(test)]\nmod tests;\nfn g() { unsafe { libc::pipe(p) }; }\n"), 1);
}
