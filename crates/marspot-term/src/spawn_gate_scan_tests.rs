//! Every spawn, exec and two-step descriptor creation in the shell, the
//! session and the libraries they link goes through the spawn gate. The
//! core binary is not covered.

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
    ("crates/marspot-term/src/spawn_gate.rs", "the gate itself"),
    ("crates/marspot-term/src/test_env.rs", "spawns for tests only"),
    ("crates/marspot-peer/src/hook_report.rs", "forks in a hook process that runs one thread"),
];

/// Creations a file may have beyond its gate calls, and why.
const BEYOND: &[(&str, usize, &str)] = &[
    ("crates/marspot-term/src/uds_path.rs", 2, "std bind and connect off macOS"),
    ("crates/marspot-term/src/pty.rs", 1, "execvp in the child forked inside the gate"),
];

const SPAWNS: &[&str] = &[".spawn()", ".output()", ".status()", ".exec()"];
const STD_CREATIONS: &[&str] = &[
    "UnixStream::pair",
    "UnixStream::connect(",
    "UnixListener::bind(",
    "UnixDatagram::",
    "TcpStream::connect(",
    "TcpListener::bind(",
    "UdpSocket::bind(",
    "io::pipe(",
];
const CALLS: &[&str] = &["socket(", "socketpair(", "pipe(", "forkpty(", "openpty(", "fork(", "dup(", "execv(", "execvp(", "posix_spawn("];
const GATES: &[&str] = &["spawn_gate::creating(", "spawn_gate::replacing("];

fn repo() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

fn declares_module(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("mod ") || (t.starts_with("pub") && t.split_whitespace().nth(1) == Some("mod"))
}

/// The text before a trailing `#[cfg(test)]` module, comment lines
/// blanked so that line numbers still match.
fn production(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let end = (0..lines.len())
        .find(|&i| {
            lines[i].starts_with("#[cfg(test)]")
                && lines[i + 1..].iter().find(|l| !l.trim_start().starts_with("#[")).is_some_and(|l| declares_module(l))
        })
        .unwrap_or(lines.len());
    lines[..end].iter().map(|l| if l.trim_start().starts_with("//") { "\n".to_string() } else { format!("{l}\n") }).collect()
}

fn sources() -> Vec<(String, String)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().into_owned();
            if p.is_dir() {
                if name != "tests" && !rel.starts_with("src/bin/marspot-core") {
                    walk(root, &p, out);
                }
            } else if name.ends_with(".rs") && !name.contains("tests") && !rel.starts_with("src/bin/marspot-core") {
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

/// What in `text`, the production part of `rel`, skips the gate.
fn violations(rel: &str, text: &str) -> Vec<String> {
    if EXEMPT.iter().any(|(f, _)| *f == rel) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let builds = ["Command::new(", "process::Command", "mut Command"].iter().any(|t| text.contains(t));
    if builds {
        for t in SPAWNS.iter().filter(|t| text.contains(**t)) {
            out.push(format!("{rel}: `{t}` on a command, not through spawn_gate"));
        }
    }
    let raw = CALLS.iter().flat_map(|c| ["libc::", "marspot_sys::"].map(|p| format!("{p}{c}")));
    let made: usize = STD_CREATIONS.iter().map(|t| text.matches(t).count()).sum::<usize>()
        + raw.map(|t| text.matches(t.as_str()).count()).sum::<usize>();
    let gated: usize = GATES.iter().map(|t| text.matches(t).count()).sum();
    let beyond = BEYOND.iter().find(|(f, ..)| *f == rel).map_or(0, |b| b.1);
    if made > gated + beyond {
        out.push(format!("{rel}: {made} descriptor creations or execs, {gated} inside spawn_gate"));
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

#[test]
fn every_spawn_and_two_step_creation_goes_through_the_gate() {
    let sources = sources();
    assert!(sources.len() > 400, "found {} sources: looking in the wrong place", sources.len());
    for (f, ..) in BEYOND.iter().map(|b| (b.0, b.1)).chain(EXEMPT.iter().map(|e| (e.0, 0))) {
        assert!(sources.iter().any(|(p, _)| p == f), "{f} moved");
    }
    let found: Vec<String> = sources.iter().flat_map(|(p, t)| violations(p, t)).collect();
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn the_scan_catches_what_skips_the_gate() {
    let spawn = "fn f() { std::process::Command::new(\"x\").spawn(); }\n";
    assert_eq!(violations("a.rs", spawn).len(), 1);
    let pipe = "fn f() { unsafe { libc::pipe(p) }; }\n";
    assert_eq!(violations("a.rs", pipe).len(), 1);
    let gated = "fn f() { spawn_gate::creating(|| unsafe { libc::pipe(p) }); }\n";
    assert!(violations("a.rs", gated).is_empty());
    let open = "fn f() { libc::open(p, libc::O_RDWR) }\n";
    assert_eq!(violations("a.rs", open).len(), 1);
    for m in ["mod tests", "pub(crate) mod tests"] {
        let in_test = format!("fn g() {{}}\n#[cfg(test)]\n{m} {{\n{spawn}}}\n");
        assert!(violations("a.rs", &production(&in_test)).is_empty(), "{m}");
    }
}
