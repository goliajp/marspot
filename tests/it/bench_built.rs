//! bin/bench.sh measures only binaries built from the tree under test:
//! `bin/_bench-built.sh` reads each binary's `MARSPOT_FP` marker and
//! exits 1 when one names another commit.
//!
//! Each case runs a copy of the script from a temporary root, as
//! `<root>/bin/_bench-built.sh`, on copies of a real binary whose marker
//! is rewritten to the commit under test.  The root is either a small
//! git repository or, as in a runner's copy, no repository at all with
//! the commit in MARSPOT_GIT_SHA.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use marspot_term::test_env::TempDir;

use super::install_layers::{commit, copy_with_commit, git};

/// `root/bin/_bench-built.sh`, copied from this tree.
fn script_in(root: &Path) -> PathBuf {
    let to = root.join("bin/_bench-built.sh");
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("bin/_bench-built.sh"), &to).unwrap();
    to
}

/// Run the script under `root` on `bins`; git looks for no repository
/// above `ceiling`.
fn check(root: &Path, ceiling: &Path, env: &[(&str, &str)], bins: &[&Path]) -> Output {
    Command::new("bash")
        .arg(script_in(root))
        .args(bins)
        .env("GIT_CEILING_DIRECTORIES", ceiling)
        .env_remove("MARSPOT_GIT_SHA")
        .envs(env.iter().copied())
        .output()
        .unwrap()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// A repository at one commit; returns it and the commit's full sha.
fn repo(tmp: &TempDir) -> (PathBuf, String) {
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    commit(&repo, "pub fn a() {}\n");
    let full = git(&repo, &["rev-parse", "HEAD"]);
    (repo, full)
}

#[test]
fn a_binary_built_from_head_is_measured() {
    let tmp = TempDir::new("bench-built-head");
    let (repo, full) = repo(&tmp);
    let bin = copy_with_commit("marspot-peer", tmp.path(), &full[..8]);
    let out = check(&repo, tmp.path(), &[], &[&bin]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
}

#[test]
fn a_binary_built_from_another_commit_is_refused() {
    let tmp = TempDir::new("bench-built-other");
    let (repo, full) = repo(&tmp);
    let other = if full.starts_with("0ddba11a") { "0ddba11b" } else { "0ddba11a" };
    let bin = copy_with_commit("marspot-peer", tmp.path(), other);
    let out = check(&repo, tmp.path(), &[], &[&bin]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(stderr(&out).contains("rebuild before measuring"), "{}", stderr(&out));
}

/// `rev-parse --short=8` gives more than 8 characters when 8 are
/// ambiguous; such a marker still names HEAD.  Fewer than 8 never do.
#[test]
fn a_marker_longer_than_8_that_prefixes_head_is_measured() {
    let tmp = TempDir::new("bench-built-long");
    let (repo, full) = repo(&tmp);
    let bin = copy_with_commit("marspot-peer", tmp.path(), &full[..9]);
    let out = check(&repo, tmp.path(), &[], &[&bin]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));

    let short = tmp.path().join("short");
    std::fs::create_dir_all(&short).unwrap();
    let bin = copy_with_commit("marspot-peer", &short, &full[..7]);
    let out = check(&repo, tmp.path(), &[], &[&bin]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
}

/// A runner's copy is no repository: the commit comes from
/// MARSPOT_GIT_SHA, and its -dirty mark, like the marker's, is not
/// compared.
#[test]
fn outside_a_repository_the_commit_comes_from_marspot_git_sha() {
    let tmp = TempDir::new("bench-built-norepo");
    let root = tmp.path().join("copy");
    let clean = tmp.path().join("clean");
    let dirty = tmp.path().join("dirty");
    for d in [&root, &clean, &dirty] {
        std::fs::create_dir_all(d).unwrap();
    }
    let a = copy_with_commit("marspot-peer", &clean, "abcdef12");
    let b = copy_with_commit("marspot-peer", &dirty, "abcdef12-dirty");
    let out = check(&root, tmp.path(), &[("MARSPOT_GIT_SHA", "abcdef12-dirty")], &[&a, &b]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));

    let out = check(&root, tmp.path(), &[("MARSPOT_GIT_SHA", "12345678-dirty")], &[&a]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(stderr(&out).contains("rebuild before measuring"), "{}", stderr(&out));
}
