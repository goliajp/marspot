//! No process of ours forks while it may have other threads.
//!
//! A forked child of a multithreaded macOS process runs libSystem's
//! at-fork handlers, which abort it when another thread was inside a
//! one-time initialisation at that moment: the child dies of SIGKILL
//! before its exec.  Children are started with `marspot_term::launch`
//! (posix_spawn, nothing of ours runs in the child) instead of a
//! `Command` with `pre_exec`, `fork` or `forkpty`.  The sites still
//! left are listed below with why; the list only shrinks.

use std::path::{Path, PathBuf};

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// `(file, uses)`: the files that still fork, and how many times.
const LEFT: &[(&str, usize)] = &[
    // the shell starting the core, the madcawl host and the remote clients' process
    ("src/bin/marspot-shell/core_spawn.rs", 1),
    ("src/bin/marspot-shell/platform/madcawl_host/process.rs", 1),
    ("src/bin/marspot-shell/platform/remote/process.rs", 1),
    // an L3 starting an owner shell
    ("crates/marspot-session/src/owner_watch.rs", 1),
    // curl for the usage reading
    ("crates/marspot-usage-claude/src/http.rs", 1),
    // the embedded L3
    ("crates/marspot-embed/src/l3.rs", 1),
    // the pane's shell, which needs a controlling terminal
    ("crates/marspot-term/src/pty.rs", 1),
    // a hook process, single-threaded, that goes on in the child without an exec
    ("crates/marspot-peer/src/hook_report.rs", 1),
    // tests that start a shell on a terminal of its own, or in a session of its own
    ("src/bin/marspot-core/claude_front_tests.rs", 1),
    ("src/bin/marspot-shell/plugins/pty_op/front.rs", 2),
    ("src/bin/marspot-shell/pane_status/kernel_tests.rs", 1),
    ("crates/marspot-proc/src/pane_cwd.rs", 1),
    // tests of the descriptor sweep, which runs in a forked child
    ("crates/marspot-term/src/inherited_fds.rs", 2),
    ("crates/marspot-term/src/exec_contract_tests.rs", 1),
    // the old way, which the launcher's child is compared against
    ("crates/marspot-term/src/launch_tests.rs", 1),
    // tests whose subject is a process forked and not execed
    ("crates/marspot-session/src/line_discipline.rs", 1),
    ("crates/marspot-session/src/pty_reader/lease.rs", 1),
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries {
        let p = e.expect("a readable entry").path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// Calls that fork on a line of code (comments and declarations aside).
fn fork_uses(text: &str) -> usize {
    text.lines()
        .map(str::trim_start)
        .filter(|l| !l.starts_with("//") && !l.starts_with("pub fn") && !l.starts_with("fn "))
        .map(|l| l.matches(".pre_exec(").count() + l.matches("fork()").count() + l.matches("forkpty(").count())
        .sum()
}

#[test]
fn nothing_forks_but_the_sites_left() {
    let mut files = Vec::new();
    rust_files(&root().join("src"), &mut files);
    let crates = std::fs::read_dir(root().join("crates")).expect("crates/");
    for c in crates {
        let c = c.expect("a readable entry").path();
        // the bindings declare fork; they call nothing
        if !c.ends_with("marspot-sys") {
            rust_files(&c.join("src"), &mut files);
        }
    }
    assert!(files.len() > 100, "only {} sources were found", files.len());
    let mut wrong = Vec::new();
    let mut seen = Vec::new();
    for f in &files {
        let rel = f.strip_prefix(root()).unwrap_or(f).to_string_lossy().into_owned();
        let n = fork_uses(&std::fs::read_to_string(f).unwrap_or_default());
        let allowed = LEFT.iter().find(|(p, _)| *p == rel).map_or(0, |(_, k)| *k);
        if n != allowed {
            wrong.push(format!("{rel}: {n} fork uses, {allowed} listed"));
        }
        if n > 0 {
            seen.push(rel);
        }
    }
    for (p, _) in LEFT {
        if !seen.iter().any(|s| s == p) && !wrong.iter().any(|w| w.starts_with(p)) {
            wrong.push(format!("{p}: listed but not found"));
        }
    }
    assert!(wrong.is_empty(), "fork outside the list (start children with marspot_term::launch):\n{}", wrong.join("\n"));
}
