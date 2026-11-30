use super::*;

#[test]
fn list_all_procs_returns_at_least_self() {
    let pid = std::process::id() as i32;
    let procs = list_all_procs();
    assert!(!procs.is_empty(), "sysctl returned empty proc table");
    assert!(
        procs.iter().any(|p| p.pid == pid),
        "self pid {} missing from sysctl table",
        pid
    );
}

#[test]
fn proc_cwd_resolves_for_self() {
    let pid = std::process::id() as i32;
    let cwd = proc_cwd(pid).expect("proc_cwd None for self");
    assert!(cwd.is_absolute(), "cwd not absolute: {:?}", cwd);
}

#[test]
fn proc_cmdline_contains_test_binary_path() {
    let pid = std::process::id() as i32;
    let line = proc_cmdline(pid).expect("proc_cmdline None for self");
    // Just check we got non-empty argv — the actual path will be
    // some cargo target/debug/deps/<hash> file.
    assert!(!line.is_empty(), "cmdline empty");
}

#[test]
fn proc_env_value_reads_self_path() {
    // PATH is always set in a cargo-spawned test process.  We
    // don't pin to a specific value — just that we got SOMETHING
    // non-empty and matching what std::env reports.
    let pid = std::process::id() as i32;
    let path_via_proc = proc_env_value(pid, "PATH").expect("PATH None");
    let path_via_env = std::env::var("PATH").expect("env var PATH");
    assert_eq!(path_via_proc, path_via_env);
}

#[test]
fn proc_env_value_returns_none_for_missing_key() {
    let pid = std::process::id() as i32;
    assert!(proc_env_value(pid, "MARSPOT_TEST_NOT_A_REAL_VAR_XYZ").is_none());
}

#[test]
fn proc_env_values_reads_several_keys_at_once() {
    let pid = std::process::id() as i32;
    let got = proc_env_values(pid, &["PATH", "MARSPOT_TEST_NOT_A_REAL_VAR_XYZ"]).expect("own environment");
    assert_eq!(got, vec![std::env::var("PATH").ok(), None]);
    assert!(proc_env_values(-1, &["PATH"]).is_none());
}

#[test]
fn descendants_of_self_includes_at_most_self_subtree() {
    let pid = std::process::id() as i32;
    let procs = list_all_procs();
    let descendants = descendants_of(pid, &procs);
    // Self isn't included; descendants may or may not exist
    // depending on whether the test runner forked anything.
    assert!(!descendants.iter().any(|p| p.pid == pid));
}

#[test]
fn tree_rooted_at_self_root_pid_matches() {
    let pid = std::process::id() as i32;
    let procs = list_all_procs();
    let node = tree_rooted_at(pid, &procs).expect("self not in proc table");
    assert_eq!(node.pid, pid);
    // Children deterministic order:
    let pids: Vec<i32> = node.children.iter().map(|c| c.pid).collect();
    let mut sorted = pids.clone();
    sorted.sort();
    assert_eq!(pids, sorted, "children not sorted by pid");
}

#[test]
fn flatten_pre_order_visits_root_first_then_children_recursively() {
    // Construct a synthetic tree without OS calls so this test is
    // deterministic.
    let leaf_a = ProcNode { pid: 10, ppid: 5, comm: "a".into(), children: vec![] };
    let leaf_b = ProcNode { pid: 11, ppid: 5, comm: "b".into(), children: vec![] };
    let mid = ProcNode { pid: 5, ppid: 1, comm: "mid".into(), children: vec![leaf_a, leaf_b] };
    let root = ProcNode { pid: 1, ppid: 0, comm: "root".into(), children: vec![mid] };
    let flat: Vec<(usize, i32)> = flatten_pre_order(&root)
        .into_iter()
        .map(|(d, n)| (d, n.pid))
        .collect();
    assert_eq!(
        flat,
        vec![(0, 1), (1, 5), (2, 10), (2, 11)],
        "pre-order: root, mid, leaf_a, leaf_b at depths 0,1,2,2"
    );
}

#[test]
fn pid_is_alive_self_true() {
    assert!(pid_is_alive(std::process::id() as i32));
}

#[test]
fn pid_is_alive_invalid_false() {
    assert!(!pid_is_alive(0));
    assert!(!pid_is_alive(1)); // init/launchd — never want to kill anyway
    assert!(!pid_is_alive(-1));
}

#[test]
fn kill_pid_refuses_pid_le_1() {
    let err = kill_pid(0, marspot_sys::SIGTERM).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
    let err = kill_pid(1, marspot_sys::SIGTERM).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
}

/// Pins the calling convention against a real child.  The first
/// version of `child_pids` treated the return value as a byte
/// count and so reported "no children" for every process with
/// fewer than four — which made the whole suspended-job detection
/// inert while every synthetic test still passed.
#[test]
fn child_pids_finds_a_real_child_process() {
    let mut child = marspot_term::test_env::ChildGuard::new(
        std::process::Command::new("/bin/sleep")
            .arg("5")
            .spawn()
            .expect("spawn /bin/sleep"),
    );
    // The child is visible as soon as fork returns; no wait needed
    // beyond the spawn itself.
    let me = std::process::id() as i32;
    let kids = child_pids(me);
    let found = kids.contains(&(child.id() as i32));
    let _ = child.kill();
    let _ = child.wait();
    assert!(found, "spawned child {} missing from {:?}", child.id(), kids);
}

/// CPU time is monotonic and moves when work happens — the two
/// properties the idle policy relies on.
#[test]
fn proc_cpu_time_ns_is_monotonic_and_grows_under_load() {
    let me = std::process::id() as i32;
    let before = proc_cpu_time_ns(me).expect("cpu time for self");
    // Burn a measurable slice of CPU without sleeping (a sleep
    // would prove nothing — the point is that *work* moves it).
    let mut acc = 0u64;
    for i in 0..8_000_000u64 {
        acc = acc.wrapping_add(i ^ acc.rotate_left(7));
    }
    std::hint::black_box(acc);
    let after = proc_cpu_time_ns(me).expect("cpu time for self");
    assert!(after >= before, "cpu time went backwards: {before} → {after}");
    assert!(
        after > before,
        "burning 8M iterations must show up as CPU time ({before} → {after})"
    );
    assert!(proc_cpu_time_ns(-1).is_none());
}

#[test]
fn child_pids_of_a_pid_with_no_children_is_empty() {
    // pid 1 (launchd) has children; a pid that cannot exist has
    // none and must not panic.
    assert!(child_pids(-1).is_empty());
}
