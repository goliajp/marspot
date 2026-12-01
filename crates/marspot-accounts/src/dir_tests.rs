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
fn an_existing_directory_and_files_of_ours_are_closed() {
    let base = fresh("existing");
    let d = Dir::at(base.join("accounts"));
    let subs = [d.root().to_path_buf(), d.leases(), d.facts(), d.root().join("usage")];
    for p in &subs {
        std::fs::create_dir_all(p).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let line = Line { at: 1_795_000_000, kind: "placed".into(), holder: "app".into(), profile: None, model: None, session: 1, detail: String::new() };
    let day = d.facts().join(format!("claude-{}.log", facts::day(line.at)));
    for p in [d.pick_lock(), d.poll_lock(), day.clone()] {
        std::fs::write(&p, b"").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    d.create().unwrap();
    for p in &subs {
        assert_eq!(mode(p), DIR_MODE, "{}", p.display());
    }
    drop(FileLock::pick(&d).unwrap());
    drop(FileLock::poll(&d).unwrap());
    assert!(facts::append(&d, Agent::Claude, Weight::Fact, &line).unwrap());
    for p in [d.pick_lock(), d.poll_lock(), day] {
        assert_eq!(mode(&p), FILE_MODE, "{}", p.display());
    }
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_directory_another_user_owns_keeps_its_mode() {
    // a real root-owned directory, checked only through the owner test:
    // nothing is created under it
    let p = Path::new("/private/tmp");
    let md = std::fs::metadata(p).unwrap();
    assert_ne!(std::os::unix::fs::MetadataExt::uid(&md), unsafe { marspot_sys::geteuid() }, "the test needs a directory another user owns");
    let before = md.permissions().mode() & 0o7777;
    tighten_dir(p).unwrap();
    assert_eq!(mode_all(p), before);
}

fn mode_all(p: &Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o7777
}

#[test]
fn a_symlinked_root_or_subdirectory_is_not_chmod_ed() {
    let base = fresh("links");
    let target = base.join("target");
    let elsewhere = base.join("elsewhere");
    for p in [&target, &elsewhere] {
        std::fs::create_dir_all(p).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let root = base.join("accounts");
    std::os::unix::fs::symlink(&target, &root).unwrap();
    let d = Dir::at(root.clone());
    std::fs::create_dir_all(target.join("usage")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, target.join("leases")).unwrap();
    d.create().unwrap();
    assert_eq!(mode(&target), 0o755, "the root's link target");
    assert_eq!(mode(&elsewhere), 0o755, "the leases link target");
    assert_eq!(mode(&target.join("facts")), DIR_MODE, "a real subdirectory is still closed");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_symlink_in_a_files_place_is_not_opened() {
    let base = fresh("filelink");
    let d = Dir::at(base.join("accounts"));
    d.create().unwrap();
    let other = base.join("other");
    std::fs::write(&other, b"").unwrap();
    std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o644)).unwrap();
    std::os::unix::fs::symlink(&other, d.pick_lock()).unwrap();
    assert!(FileLock::pick(&d).is_err());
    assert_eq!(mode(&other), 0o644);
    let _ = std::fs::remove_dir_all(&base);
}

fn chflags(flag: &str, p: &Path) {
    let ok = std::process::Command::new("/usr/bin/chflags").arg(flag).arg(p).status().unwrap().success();
    assert!(ok, "chflags {flag} {}", p.display());
}

#[test]
fn a_refused_chmod_does_not_fail_the_directory_or_the_file() {
    // an immutable entry is a real one whose chmod the kernel refuses
    // with EPERM, as SMB, NFS or exFAT can
    let base = fresh("refused");
    let d = Dir::at(base.join("accounts"));
    std::fs::create_dir_all(d.leases()).unwrap();
    std::fs::set_permissions(d.leases(), std::fs::Permissions::from_mode(0o755)).unwrap();
    let file = d.root().join("held");
    std::fs::write(&file, b"").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    chflags("uchg", &d.leases());
    chflags("uchg", &file);
    let made = d.create();
    let f = File::open(&file).unwrap();
    let tightened = tighten_file(&f);
    chflags("nouchg", &d.leases());
    chflags("nouchg", &file);
    made.unwrap();
    tightened.unwrap();
    assert_eq!(mode(&d.leases()), 0o755);
    assert_eq!(mode(&file), 0o644);
    assert_eq!(mode(&d.facts()), DIR_MODE, "the rest of the directory is still made");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn group_or_other_bits_count_as_open() {
    assert!(!open_to_others(0o700));
    assert!(open_to_others(0o750));
    assert!(open_to_others(0o701));
    assert!(open_to_others(0o755));
}
