//! A session's registry entry names no shell (`shell_child_pid = 0`)
//! from its bind until its shell runs.  0 is no process to kill(2): it is
//! the caller's own process group, so a script that took it for a pane
//! shell would signal itself.  Every script under bin/ reads the field
//! through `bin/_entry-shell.sh`, which takes only a pid above 1 for a
//! shell, and that helper is run here over entries of each kind.

use std::path::{Path, PathBuf};
use std::process::Command;

use marspot_term::test_env::TempDir;

const HELPER: &str = "bin/_entry-shell.sh";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn scripts(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            scripts(&p, out);
        } else {
            out.push(p);
        }
    }
}

#[test]
fn only_the_helper_reads_shell_child_pid_in_bin() {
    let root = root();
    let mut files = Vec::new();
    scripts(&root.join("bin"), &mut files);
    assert!(files.len() > 50, "bin/ listed {} files: the walk did not see the scripts", files.len());
    let readers: Vec<String> = files
        .iter()
        .filter(|p| std::fs::read(p).is_ok_and(|b| b.windows(15).any(|w| w == b"shell_child_pid")))
        .map(|p| p.strip_prefix(&root).unwrap().display().to_string())
        .collect();
    assert_eq!(readers, vec![HELPER.to_string()], "read shell_child_pid through entry_shell_pid instead");
}

/// `entry_shell_pid` (or, with `wait`, `wait_entry_shell_pid ... 0`) over
/// an entry whose shell line is `line`: what it printed and its status.
fn read(dir: &Path, line: Option<&str>, wait: bool) -> (String, bool) {
    let entry = dir.join("entry.toml");
    let mut body = String::from("id = 7\npid = 4321\nsocket = \"s\"\n");
    if let Some(l) = line {
        body.push_str(l);
        body.push('\n');
    }
    std::fs::write(&entry, body).unwrap();
    let call = if wait { "wait_entry_shell_pid \"$2\" 0" } else { "entry_shell_pid \"$2\"" };
    let out = Command::new("/bin/bash")
        .arg("-c")
        .arg(format!("set -u; source \"$1\"; {call}"))
        .arg("bash")
        .arg(root().join(HELPER))
        .arg(&entry)
        .output()
        .unwrap();
    (String::from_utf8(out.stdout).unwrap(), out.status.success())
}

#[test]
fn no_shell_yet_reads_as_none() {
    let dir = TempDir::new("entry-shell");
    assert_eq!(read(dir.path(), Some("shell_child_pid = 4242"), false), ("4242\n".into(), true));
    assert_eq!(read(dir.path(), Some("shell_child_pid = 0"), false), (String::new(), true));
    assert_eq!(read(dir.path(), Some("shell_child_pid = 1"), false), (String::new(), true));
    assert_eq!(read(dir.path(), Some("shell_child_pid = -5"), false), (String::new(), true));
    assert_eq!(read(dir.path(), None, false), (String::new(), true));
    assert_eq!(read(dir.path(), Some("shell_child_pid = 4242"), true), ("4242\n".into(), true));
    assert_eq!(read(dir.path(), Some("shell_child_pid = 0"), true), (String::new(), false));
}
