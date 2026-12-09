use super::*;

pub(crate) fn temp_dir(name: &str) -> Dir {
    let d = Dir::at(std::env::temp_dir().join(format!("marspot-accounts-{name}-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(d.root());
    d.create().unwrap();
    d
}

fn me() -> i32 {
    std::process::id() as i32
}

pub(crate) fn sample(pid: i32) -> Lease {
    Lease {
        agent: Agent::Claude,
        profile: 3,
        class: ModelClass::Restricted,
        model: Some("fable-5-2".into()),
        rate: 0.0067,
        pid,
        proc_start: live::lstart(pid).unwrap_or_else(|| "Thu Jan  1 00:00:00 1970".into()),
        holder: Holder::Embed("test-host".into()),
        session: 17,
        at: 1_795_000_000,
        until: None,
        hours: None,
        name: String::new(),
    }
}

#[test]
fn a_lease_reads_back_as_written() {
    let l = sample(me());
    assert_eq!(parse(&l.to_json()), Parsed::Lease(l.clone()));
    let l2 = Lease { model: None, until: Some(5), holder: Holder::App, class: ModelClass::Plain, ..l };
    assert_eq!(parse(&l2.to_json()), Parsed::Lease(l2.clone()));
    let run = Lease { hours: Some(0.5), ..l2 };
    assert!(run.to_json().contains("\"hours\":0.5"), "{}", run.to_json());
    assert_eq!(parse(&run.to_json()), Parsed::Lease(run));
}

#[test]
fn unknown_fields_are_skipped_and_a_newer_version_is_refused() {
    let mut text = sample(me()).to_json();
    text.insert_str(1, "\"later\":{\"x\":[1,2]},");
    assert!(matches!(parse(&text), Parsed::Lease(_)));
    let newer = text.replacen("\"v\":1", "\"v\":2", 1);
    assert_eq!(parse(&newer), Parsed::Newer(2));
}

#[test]
fn hostile_or_corrupt_text_is_not_a_lease_and_never_panics() {
    let good = sample(me()).to_json();
    let cases = [
        String::new(),
        "{".into(),
        "null".into(),
        "[]".into(),
        "{\"v\":1}".into(),
        "{\"v\":0.5}".into(),
        "{\"v\":-1}".into(),
        "{\"v\":0}".into(),
        "{\"v\":\"1\"}".into(),
        good.replace("\"claude\"", "\"other\""),
        good.replace("\"profile\":3", "\"profile\":300"),
        good.replace("\"profile\":3", "\"profile\":-1"),
        good.replace("\"class\":\"restricted\"", "\"class\":\"gold\""),
        good.replace("\"embed:test-host\"", "\"embed:\""),
        good.replace(&format!("\"pid\":{}", me()), "\"pid\":1"),
        good.replace(&format!("\"pid\":{}", me()), "\"pid\":1e300"),
        good.replace("\"rate\":0.0067", "\"rate\":-3"),
        good.replace("\"model\":\"fable-5-2\"", "\"model\":7"),
        "[".repeat(10_000),
        "\u{0}\u{1}\u{fffd}".into(),
    ];
    for c in &cases {
        assert_eq!(parse(c), Parsed::Corrupt, "{c:.80}");
    }
}

#[test]
fn the_lock_holder_removes_what_does_not_count() {
    let d = temp_dir("sweep");
    let alive = write(&d, sample(me())).unwrap();
    let dead = write(&d, Lease { proc_start: "Thu Jan  1 00:00:00 1970".into(), ..sample(me()) }).unwrap();
    let expired = write(&d, Lease { until: Some(1), ..sample(me()) }).unwrap();
    std::fs::write(d.leases().join("junk.lease"), "not json").unwrap();
    std::fs::write(d.leases().join("huge.lease"), "x".repeat(MAX_BYTES as usize + 1)).unwrap();
    std::fs::write(d.leases().join(".half.tmp"), "{").unwrap();
    let now = crate::unix_now();
    // a reader without the lock leaves everything in place
    assert_eq!(live(&d, now).unwrap().iter().map(|l| l.name.clone()).collect::<Vec<_>>(), vec![alive.name.clone()]);
    assert_eq!(read_all(&d).unwrap().len(), 5);
    let lock = crate::FileLock::pick(&d).unwrap();
    let kept = sweep(&d, now, &lock).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].name, alive.name);
    let left: Vec<String> = read_all(&d).unwrap().into_iter().map(|(n, _)| n).collect();
    assert_eq!(left, vec![alive.name]);
    assert!(!d.leases().join(&dead.name).exists() && !d.leases().join(&expired.name).exists());
    let _ = std::fs::remove_dir_all(d.root());
}

#[test]
fn a_file_that_cannot_be_removed_does_not_stop_the_sweep() {
    use std::os::unix::fs::PermissionsExt as _;
    let d = temp_dir("stuck");
    let alive = write(&d, sample(me())).unwrap();
    std::fs::write(d.leases().join("junk.lease"), "not json").unwrap();
    std::fs::set_permissions(d.leases(), std::fs::Permissions::from_mode(0o500)).unwrap();
    let lock = crate::FileLock::pick(&d).unwrap();
    let kept = sweep(&d, crate::unix_now(), &lock);
    std::fs::set_permissions(d.leases(), std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(kept.unwrap().into_iter().map(|l| l.name).collect::<Vec<_>>(), vec![alive.name]);
    assert!(d.leases().join("junk.lease").exists(), "it could not be removed, and counted for nothing");
    let _ = std::fs::remove_dir_all(d.root());
}

#[test]
fn a_temporary_file_left_over_is_removed_once_it_is_a_minute_old() {
    let d = temp_dir("temps");
    let old = d.leases().join(".x.lease.tmp");
    let young = d.leases().join(".y.lease.tmp");
    std::fs::write(&young, "{").unwrap();
    let f = std::fs::File::create(&old).unwrap();
    f.set_modified(std::time::SystemTime::now() - TEMP_LEFT - std::time::Duration::from_secs(1)).unwrap();
    drop(f);
    let lock = crate::FileLock::pick(&d).unwrap();
    sweep(&d, crate::unix_now(), &lock).unwrap();
    assert!(!old.exists(), "left over from a write that did not finish");
    assert!(young.exists(), "a write may still be under way");
    let _ = std::fs::remove_dir_all(d.root());
}

#[test]
fn a_newer_lease_stops_the_pick_and_is_left_alone() {
    let d = temp_dir("newer");
    let newer = sample(me()).to_json().replacen("\"v\":1", "\"v\":9", 1);
    std::fs::write(d.leases().join("future.lease"), newer).unwrap();
    let lock = crate::FileLock::pick(&d).unwrap();
    let r = sweep(&d, crate::unix_now(), &lock);
    assert!(matches!(r, Err(Error::Version { theirs: 9, ours: (1, 1), .. })));
    assert!(d.leases().join("future.lease").exists());
    assert!(matches!(live(&d, crate::unix_now()), Err(Error::Version { .. })));
    let _ = std::fs::remove_dir_all(d.root());
}

#[test]
fn names_are_unique_and_never_start_with_a_dot() {
    let d = temp_dir("names");
    let a = write(&d, sample(me())).unwrap();
    let b = write(&d, sample(me())).unwrap();
    assert_ne!(a.name, b.name);
    assert!(a.name.starts_with("embed.test-host-") && a.name.ends_with(".lease"));
    remove(&d, &a.name).unwrap();
    remove(&d, &a.name).unwrap();
    let _ = std::fs::remove_dir_all(d.root());
}
