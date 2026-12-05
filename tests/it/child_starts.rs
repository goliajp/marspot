//! How processes of ours start children and replace their own image,
//! checked per call site over the production code of every crate, the
//! build scripts, examples, benches and fuzz targets.
//!
//! A forked child of a multithreaded macOS process runs libSystem's
//! at-fork handlers, which abort it when another thread was inside a
//! one-time initialisation at that moment: the child dies of SIGKILL
//! before its exec.  So every child of the product starts through
//! `marspot_term::launch` (posix_spawn, `POSIX_SPAWN_CLOEXEC_DEFAULT`,
//! nothing of ours runs in the child): no `Command` spawn, `pre_exec`,
//! fork of any kind, libc spawn (`posix_spawn`, `system`, `popen`) or
//! exec anywhere else, called or taken as a function pointer.  A
//! `Command`'s stdio settings cannot be read back, so `Stdio` has no use
//! either.  Whose `.status()` a line asks cannot be read off the text,
//! so every one is a command's unless `STATUSES` says whose it is.  Tools (`scan::Scope::Tool`) may
//! use std's `Command`, which posix_spawns, and nothing that forks.
//!
//! In the processes that replace their own image (the shell, the session
//! and what they link), every exec of this image, two-step descriptor
//! creation and accept also runs under `marspot_term::exec_lock`.
//!
//! The sites that must stay are in `LEFT` with why; the list only shrinks.

#[path = "child_starts/files.rs"]
mod files;
#[path = "child_starts/fixtures.rs"]
mod fixtures;
#[path = "child_starts/lex.rs"]
mod lex;
#[path = "child_starts/scan.rs"]
mod scan;

/// Files the rules do not apply to, and why.
const EXEMPT: &[(&str, &str)] = &[
    ("crates/marspot-term/src/launch.rs", "the launcher itself"),
    ("crates/marspot-term/src/launch_posix.rs", "the launcher itself, on macOS"),
    ("crates/marspot-term/src/launch_fork.rs", "the launcher off macOS, built only to keep the core libraries portable"),
    ("crates/marspot-term/src/fd_window.rs", "the test probe, built for tests and the test-hooks feature only"),
    ("crates/marspot-term/src/test_env.rs", "spawns for tests only"),
];

/// Single call sites that stay: (file, text of the line, why).
const LEFT: &[(&str, &str, &str)] = &[
    ("crates/marspot-term/src/uds_path.rs", "return UnixListener::bind(path);", "std bind off macOS, where SOCK_CLOEXEC is atomic"),
    ("crates/marspot-term/src/uds_path.rs", "return UnixStream::connect(path);", "std connect off macOS, where SOCK_CLOEXEC is atomic"),
    (
        "crates/marspot-term/src/exec_lock.rs",
        "let fd = marspot_sys::accept(lfd, std::ptr::null_mut(), std::ptr::null_mut());",
        "accept_marked, called only inside creating",
    ),
    (
        "crates/marspot-term/src/pty_spawn.rs",
        "marspot_sys::execvp(*argv.add(4), argv.add(5));",
        "the pane's shell trampoline: a load-time initialiser, before main and any thread, execs the shell",
    ),
    (
        "crates/marspot-peer/src/hook_report.rs",
        "match unsafe { marspot_sys::fork() } {",
        "a hook process that goes on in the child without an exec, forking only once it read it has one thread",
    ),
];

/// Lines whose `.status()` is no std command's: (file, text of the
/// line, whose status it is).  A new one is listed here once its
/// receiver is known; a command's goes through `launch::status`.
const STATUSES: &[(&str, &str, &str)] = &[
    ("src/bin/marspot-shell/pane_status.rs", r#"out.push_str(&format!("{}\t{}\t{}\t{}\n", sid, m.status().label(), secs, bytes));"#, "a pane's status machine"),
    ("src/bin/marspot-shell/pane_status.rs", ".map(|(sid, m)| (*sid, (m.status().clone(), m.age(now), m.quiescent())))", "a pane's status machine"),
    ("src/bin/marspot-shell/pane_status/due.rs", "match m.status() {", "a pane's status machine"),
    ("src/bin/marspot-shell/pane_status/due.rs", "if *m.status() == PaneStatus::AwaitingUser && m.age(last) < RESTING_AFTER {", "a pane's status machine"),
    ("src/bin/marspot-shell/plugins/usage/feed.rs", r#"("status", self.status().into()),"#, "an account's usage reading"),
    (
        "src/bin/marspot-shell/plugins/usage/feed_load.rs",
        r#"a.limit_reached = row.str_at("status") == Some("rejected") && a.status() != "rejected";"#,
        "an account's usage reading",
    ),
    ("src/bin/marspot-shell/plugins/pty_op/terminate.rs", "let known = e.watch.as_mut().is_none_or(|w| w.status().is_some());", "an exit watch on a pid"),
    ("src/render_metal/window_render.rs", "let st = cmd.status();", "a Metal command buffer"),
    (
        "crates/marspot-peer/src/mail/side.rs",
        r#"SideReq::Relays => ok(vec![("relays", Value::Arr(self.relays.list())), ("panes", self.post.status())]),"#,
        "the mail post office",
    ),
    ("crates/marspot-peer/src/mail/side.rs", r#"ok(vec![("panes", self.post.status())])"#, "the mail post office"),
    ("crates/marspot-relay/src/service.rs", "Some(why) => Err(status(StatusCode::PermissionDenied, why.status())),", "a refusal's wire status"),
    ("crates/marspot-remote/src/ws.rs", "payload.extend_from_slice(why.status().as_bytes());", "a refusal's wire status"),
];

fn repo() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn every_child_start_exec_accept_and_two_step_creation_follows_the_rules() {
    let sources = files::sources(&repo());
    assert!(sources.len() > 1000, "found {} sources: looking in the wrong place", sources.len());
    let read = |f: &str, s: scan::Scope| sources.iter().any(|(p, _, scope)| p.starts_with(f) && *scope == s);
    assert!(read("build.rs", scan::Scope::Tool) && read("crates/marspot-session/examples/", scan::Scope::Tool), "the tools are read");
    assert!(read("fuzz/fuzz_targets/", scan::Scope::Tool) && read("crates/marspot-remote-proto/fuzz/", scan::Scope::Tool), "and the fuzz targets");
    let skipped = |f: &str| !sources.iter().any(|(p, _, _)| p == f);
    assert!(skipped("crates/marspot-term/src/pty_spawn_tests.rs") && skipped("src/bin/marspot-shell/plugins/helpers/tests_smoke.rs"), "tests are not");
    for (f, _) in EXEMPT {
        assert!(sources.iter().any(|(p, _, _)| p == f), "{f} moved");
    }
    for (f, line, _) in LEFT {
        let text = &sources.iter().find(|(p, _, _)| p == f).unwrap_or_else(|| panic!("{f} moved")).1;
        assert!(text.lines().any(|l| l.trim() == *line), "{f}: the listed line `{line}` is gone: take it off LEFT");
    }
    for (f, line, _) in STATUSES {
        let text = &sources.iter().find(|(p, _, _)| p == f).unwrap_or_else(|| panic!("{f} moved")).1;
        assert!(text.lines().any(|l| l.trim() == *line), "{f}: the listed line `{line}` is gone: take it off STATUSES");
    }
    let found: Vec<String> = sources.iter().flat_map(|(p, t, s)| scan::violations(p, t, *s)).collect();
    assert!(found.is_empty(), "start children with marspot_term::launch:\n{}", found.join("\n"));
}
