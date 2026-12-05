//! The scan proven on samples: each kind it must flag, per call site,
//! and what it must leave alone.

use std::path::PathBuf;

use super::files::TestOnly;
use super::scan::{Scope, production, violations};

fn one(rel: &str, src: &str, scope: Scope) -> usize {
    violations(rel, &production(src), scope).len()
}
fn any(src: &str) -> usize {
    one("crates/marspot-embed/src/a.rs", src, Scope::Product)
}
fn locked(src: &str) -> usize {
    one("crates/marspot-session/src/a.rs", src, Scope::Product)
}
fn tool(src: &str) -> usize {
    one("crates/marspot-session/examples/a.rs", src, Scope::Tool)
}

#[test]
fn the_scan_catches_each_kind_per_call_site() {
    // a by-value command from a grouped import
    assert_eq!(any("use std::process::{Command, Stdio};\nfn f(mut cmd: Command) { cmd.stdin(Stdio::null()).spawn(); }\n"), 2);
    assert_eq!(any("use std::process::{Command};\nfn f(cmd: Command) { let mut c = cmd; c.status(); }\n"), 1);
    assert_eq!(any("fn f(c: &mut std::process::Command) { c.output(); }\n"), 1);
    assert_eq!(any("fn f(c: &Command) { launch::spawn(c, &Opts::default()); launch::output(c); }\n"), 0);
    assert_eq!(any("fn f(c: &mut Command) { unsafe { c.pre_exec(|| Ok(())) }; }\n"), 1);
    assert_eq!(any("fn f() { unsafe { libc::fork() }; unsafe { marspot_sys::forkpty(a, b, c, d) }; }\n"), 2);
    assert_eq!(any("fn f() { unsafe { libc::posix_spawn(p, a, b, c, d, e) }; }\n"), 1);
    assert_eq!(any("fn f(c: &mut Command) { c.exec(); }\n"), 1);
    assert_eq!(any("fn f(c: &mut Command) { exec_lock::replacing(|| c.exec()); }\n"), 0);
    // creations count only where an image replaces itself
    assert_eq!(any("fn f() { unsafe { libc::pipe(p) }; }\n"), 0);
    assert_eq!(locked("fn f() { unsafe { libc::pipe(p) }; }\n"), 1);
    assert_eq!(locked("fn f(l: &UnixListener) { l.accept(); for c in l.incoming() {} }\n"), 2);
    assert_eq!(locked("fn f(l: &UnixListener) { exec_lock::accept(l); for c in exec_lock::incoming(l) {} }\n"), 0);
    assert_eq!(locked("fn f() { exec_lock::creating(|| unsafe { libc::pipe(p) }); }\n"), 0);
    // one site inside the lock does not cover another outside it
    assert_eq!(locked("fn f() { exec_lock::creating(|| unsafe { libc::pipe(p) }); unsafe { libc::pipe(q) }; }\n"), 1);
    assert_eq!(locked("fn f() { exec_lock::creating(|| g(\")\")); let s = UnixStream::pair(); }\n"), 1);
    assert_eq!(locked("fn f() { libc::open(p, libc::O_RDWR) }\n"), 1);
    // an inline test module is not production; a test module in a file of its own hides nothing here
    for m in ["mod tests {", "pub(crate) mod tests {", "pub(super) mod testkey {"] {
        assert_eq!(any(&format!("fn g() {{}}\n#[cfg(test)]\n{m}\n    fn h() {{ libc::fork(); }}\n}}\n")), 0, "{m}");
    }
    assert_eq!(any("fn g() {}\n#[cfg(all(test, target_os = \"macos\"))]\nmod tests {\n    fn h() { libc::fork(); }\n}\n"), 0);
    assert_eq!(any("#[cfg(test)]\nmod tests;\nfn g() { unsafe { libc::fork() }; }\n"), 1);
}

#[test]
fn a_status_is_a_commands_unless_its_line_is_listed() {
    // no `process::` in sight: an alias, or a command passed in
    assert_eq!(any("use std::process as p;\nfn f(c: &mut p::Command) { c.status(); }\n"), 1);
    assert_eq!(any("fn f(c: &mut Command) -> bool { c.status().is_ok() }\n"), 1);
    assert_eq!(any("fn f(c: &mut Command) { launch::status(c); }\n"), 0);
    // a file that never names Command: a command handed in by a type alias
    assert_eq!(any("fn f(c: &mut Job) { c.status(); }\n"), 1);
    // whose it is is known only for a listed line, in its file
    let metal = "fn f(cmd: &Buf) { let st = cmd.status(); }\n";
    assert_eq!(one("src/render_metal/window_render.rs", "let st = cmd.status();\n", Scope::Product), 0);
    assert_eq!(one("src/render_metal/other.rs", "let st = cmd.status();\n", Scope::Product), 1);
    assert_eq!(any(metal), 1);
    assert_eq!(tool("fn main(c: &mut Command) { c.status(); }\n"), 0, "a tool's command posix_spawns");
}

#[test]
fn libc_calls_of_common_names_are_caught_where_they_are_libc_s() {
    assert_eq!(any("use libc::{system, daemon};\nfn f() { unsafe { system(c) }; unsafe { daemon(0, 0) }; }\n"), 2);
    assert_eq!(any("use marspot_sys::*;\nfn f() { unsafe { system(c) }; }\n"), 1);
    assert_eq!(any("pub(crate) use libc::system;\nfn f() { unsafe { system(c) }; }\n"), 1);
    assert_eq!(any("fn f() { unsafe { libc::system(c) }; unsafe { marspot_sys::daemon(0, 0) }; }\n"), 2);
    // a function of our own of that name
    assert_eq!(any("fn system(a: u8) -> u8 { a }\nfn f() { system(1); menu::system(2); }\n"), 0);
    assert_eq!(any("use std::fmt::*;\nfn f() { system(1); }\n"), 0, "a glob of another crate");
}

#[test]
fn a_function_pointer_counts_as_a_call() {
    assert_eq!(any("fn f() -> unsafe extern \"C\" fn() -> i32 { libc::fork }\n"), 1);
    assert_eq!(any("fn f() { let p = marspot_sys::execvp; }\n"), 1);
    assert_eq!(any("fn f() { g(libc::posix_spawn, libc::system); }\n"), 2);
    // imported, the bare name is the pointer; the import itself is none
    assert_eq!(any("use libc::fork;\nfn f() { let p = fork; }\n"), 1);
    assert_eq!(any("use libc::{fork, vfork};\n"), 0);
    assert_eq!(any("use libc::execv;\nfn f() { exec_lock::replacing(|| g(execv)); }\n"), 0, "inside the lock");
    // not imported: a variable, a field, a longer name
    assert_eq!(any("fn f(fork: bool, x: &X) -> bool { fork && x.fork && libc::forks }\n"), 0);
    assert_eq!(tool("fn main() { let p = libc::fork; }\n"), 1, "a tool never forks");
}

#[test]
fn braces_in_literals_and_comments_do_not_move_a_test_module_s_end() {
    let closes_early = "fn g() {}\n#[cfg(test)]\nmod tests {\n    fn h() { let s = \"}\"; let c = '}'; let r = r#\"}}\"#; let b = b'}'; /* } */ }\n    // }\n    fn i() { libc::fork(); }\n}\nfn k() { libc::fork(); }\n";
    assert_eq!(any(closes_early), 1, "only k's");
    let swallows = "#[cfg(test)]\nmod tests {\n    fn h<'a>(x: &'a str) -> char { let s = \"{{\"; '{' }\n}\nfn k() { libc::fork(); }\n";
    assert_eq!(any(swallows), 1, "k is production");
    assert_eq!(any("#[cfg(test)] mod tests {\n    fn h() { libc::fork(); }\n}\nfn k() {}\n"), 0, "attribute on the declaration line");
}

#[test]
fn whitespace_does_not_hide_a_call() {
    assert_eq!(any("fn f() { unsafe { libc::posix_spawn (p, a, b, c, d, e) }; }\n"), 1);
    assert_eq!(any("fn f(c: &mut Command) { c.spawn( ); }\n"), 1);
    assert_eq!(any("fn f(c: &mut Command) {\n    c.output(\n    );\n}\n"), 1);
    assert_eq!(any("fn f() { unsafe { libc::fork ( ) }; }\n"), 1);
    assert_eq!(any("fn f(c: &mut Command) { unsafe { c.pre_exec (|| Ok(())) }; }\n"), 1);
}

#[test]
fn every_way_to_fork_spawn_or_exec_is_caught() {
    for call in [
        "libc::vfork()",
        "marspot_sys::forkpty(a, b, c, d)",
        "libc::daemon(0, 0)",
        "marspot_sys::daemon(0, 0)",
        "libc::system(cmd)",
        "libc::popen(cmd, mode)",
        "libc::posix_spawnp(p, a, b, c, d, e)",
        "libc::execve(p, a, e)",
        "libc::execv(p, a)",
        "libc::execvp(p, a)",
        "libc::execl(p, a)",
        "libc::execlp(p, a)",
        "libc::fexecve(fd, a, e)",
        "fork()",
    ] {
        assert_eq!(any(&format!("fn f() {{ unsafe {{ {call} }}; }}\n")), 1, "{call}");
    }
    // a definition, a longer name and a method of that name are no such call
    assert_eq!(any("extern \"C\" { fn fork() -> i32; }\nfn my_fork() {}\nfn g(x: &X) { my_fork(); x.fork(); }\n"), 0);
    assert_eq!(any("fn f(s: &Sys) { s.system(); let daemon = d(1); }\n"), 0, "only libc's system and daemon");
}

#[test]
fn a_tool_may_spawn_through_std_but_never_fork() {
    assert_eq!(tool("use std::process::Command;\nfn main() { Command::new(\"git\").output(); Command::new(\"x\").status(); }\n"), 0);
    assert_eq!(tool("fn main(c: &mut Command) { unsafe { c.pre_exec(|| Ok(())) }; c.spawn(); }\n"), 1);
    assert_eq!(tool("fn main(c: &mut Command) { c.uid(0); c.gid(0); c.groups(&[]); c.chroot(\"/\"); }\n"), 4, "each makes std fork");
    assert_eq!(tool("fn main(m: &Metadata) -> u32 { m.uid() }\n"), 0, "a file's owner is no command setting");
    assert_eq!(tool("fn main() { unsafe { libc::fork() }; unsafe { libc::execv(p, a) }; }\n"), 2);
    assert_eq!(tool("fn main() { let s = UnixStream::pair(); unsafe { libc::pipe(p) }; }\n"), 0, "no exec lock in a tool");
}

#[test]
fn only_what_a_test_module_declaration_names_is_left_out() {
    let p = |s: &str| PathBuf::from(format!("/r/{s}"));
    let texts = vec![
        (p("src/lib.rs"), "#[cfg(test)]\nmod tests;\n#[cfg(test)]\n#[path = \"a_tests.rs\"]\nmod a;\nmod b;\n".to_string()),
        (p("src/b.rs"), "#[cfg(all(test, target_os = \"macos\"))]\npub(in crate::x) mod fake;\nmod live_tests;\n".to_string()),
        (p("src/c.rs"), "//! only for tests\n#![cfg(test)]\n".to_string()),
        (p("src/bin/tool.rs"), "#[cfg(test)]\nmod probe;\n".to_string()),
        // the attribute on the declaration's line; an inline test module
        // whose modules are files; what a test's file declares, however
        (p("src/d.rs"), "#[cfg(test)] mod d_tests;\nmod live;\n#[cfg(test)]\nmod inline {\n    mod deep;\n}\n".to_string()),
        (p("src/d/d_tests.rs"), "#[path = \"sib.rs\"]\nmod sib;\nmod child;\n".to_string()),
    ];
    let t = TestOnly::of(&texts);
    let gone = [
        "src/tests.rs",
        "src/tests/x.rs",
        "src/tests/mod.rs",
        "src/a_tests.rs",
        "src/b/fake.rs",
        "src/b/fake/y.rs",
        "src/c.rs",
        "src/bin/probe.rs",
        "src/d/d_tests.rs",
        "src/d/inline/deep.rs",
        "src/d/sib.rs",
        "src/d/d_tests/child.rs",
    ];
    for f in gone {
        assert!(t.covers(&p(f)), "{f} is a test's");
    }
    for kept in ["src/b.rs", "src/b/live_tests.rs", "src/lib.rs", "src/testsuite.rs", "src/b/fake_tests_not.rs", "src/d.rs", "src/d/live.rs"] {
        assert!(!t.covers(&p(kept)), "{kept} is production");
    }
}

#[test]
fn an_escaped_char_ends_at_its_own_closing_quote() {
    use super::lex::block_end;
    // a quote taken for the end of '\'' starts a char literal that hides the next '{'
    for src in [r"fn f() { let a = ['\'','{']; }", r"fn f() { let a = ['\\','{']; }", r"fn f() { let a = ['\u{7b}','{']; }"] {
        assert_eq!(block_end(src, src.find('{').unwrap()), src.len() - 1, "{src}");
    }
}
