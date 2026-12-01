use std::os::unix::fs::PermissionsExt;

use super::*;
use crate::facts::{self, Line, Weight};
use crate::lease::tests::sample;
use crate::usage::Readings;
use crate::{Agent, FileLock, lease, usage};

fn mode(p: &Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

fn fresh(name: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!("marspot-accounts-dir-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    base
}

#[test]
fn a_new_directory_and_its_files_are_the_owners_only() {
    let base = fresh("modes");
    // two levels, so the recursive make is covered too
    let d = Dir::at(base.join("outer/accounts"));
    d.create().unwrap();
    for p in [base.join("outer"), d.root().to_path_buf(), d.leases(), d.facts(), d.root().join("usage")] {
        assert_eq!(mode(&p), DIR_MODE, "{}", p.display());
    }
    drop(FileLock::pick(&d).unwrap());
    drop(FileLock::poll(&d).unwrap());
    let l = lease::write(&d, sample(std::process::id() as i32)).unwrap();
    usage::write(&d, &Readings { agent: Agent::Codex, read_at: 1, accounts: Vec::new() }).unwrap();
    let line = Line { at: 1_795_000_000, kind: "placed".into(), holder: "app".into(), profile: None, model: None, session: 1, detail: String::new() };
    assert!(facts::append(&d, Agent::Claude, Weight::Fact, &line).unwrap());
    let day = d.facts().join(format!("claude-{}.log", facts::day(line.at)));
    for p in [d.pick_lock(), d.poll_lock(), d.leases().join(&l.name), d.usage(Agent::Codex), day] {
        assert_eq!(mode(&p), FILE_MODE, "{}", p.display());
    }
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn an_existing_root_keeps_its_mode() {
    let base = fresh("existing");
    std::fs::create_dir_all(&base).unwrap();
    std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o755)).unwrap();
    let d = Dir::at(base.clone());
    d.create().unwrap();
    assert_eq!(mode(&base), 0o755);
    assert_eq!(mode(&d.leases()), DIR_MODE);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn group_or_other_bits_count_as_open() {
    assert!(!open_to_others(0o700));
    assert!(open_to_others(0o750));
    assert!(open_to_others(0o701));
    assert!(open_to_others(0o755));
}
