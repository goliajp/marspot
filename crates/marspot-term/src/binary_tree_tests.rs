use super::*;

#[cfg(test)]
mod slots {
    use super::*;
    use std::io::Write;

    /// 探测只认「跑起来并且退 0」。退非 0 / 根本不存在 / 不可执行,
    /// 都必须判定为不可用 —— 这是 execv 之前唯一一道闸。
    #[test]
    fn can_start_accepts_only_a_clean_zero_exit() {
        assert!(can_start(Path::new("/usr/bin/true")), "exit 0 must pass");
        assert!(!can_start(Path::new("/usr/bin/false")), "exit 1 must fail");
        assert!(
            !can_start(Path::new("/nonexistent/marspot-core")),
            "a missing file must fail, not panic"
        );
        assert!(
            !can_start(Path::new("/etc/hosts")),
            "a non-executable must fail"
        );
    }

    fn touch(p: &Path) {
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let mut f = std::fs::File::create(p).unwrap();
        writeln!(f, "test").unwrap();
    }

    fn temp_tree(bin: &str) -> (tempdir_lite::Dir, BinaryTree) {
        let dir = tempdir_lite::Dir::new();
        let tree = BinaryTree {
            root: dir.path().to_path_buf(),
            bin_name: bin.to_string(),
        };
        (dir, tree)
    }

    #[test]
    fn has_pending_reflects_filesystem() {
        let (_d, tree) = temp_tree("marspot-core");
        assert!(!tree.has_pending());
        touch(&tree.pending());
        assert!(tree.has_pending());
    }

    #[test]
    fn promote_pending_moves_slots() {
        let (_d, tree) = temp_tree("marspot-core");
        touch(&tree.current());
        touch(&tree.pending());
        tree.promote_pending().unwrap();
        assert!(tree.current().exists());
        assert!(tree.prev().exists());
        assert!(!tree.pending().exists());
    }

    #[test]
    fn promote_fresh_install() {
        let (_d, tree) = temp_tree("marspot-core");
        touch(&tree.pending());
        tree.promote_pending().unwrap();
        assert!(tree.current().exists());
        assert!(!tree.prev().exists());
    }

    #[test]
    fn rollback_restores_prev() {
        let (_d, tree) = temp_tree("marspot-core");
        touch(&tree.current());
        touch(&tree.prev());
        std::fs::write(tree.current(), b"new").unwrap();
        std::fs::write(tree.prev(), b"old").unwrap();
        assert!(tree.rollback_to_prev().unwrap());
        assert_eq!(std::fs::read(tree.current()).unwrap(), b"old");
        assert!(tree.root.join("quarantine").join("marspot-core").exists());
    }

    #[test]
    fn rollback_without_prev_quarantines_current() {
        let (_d, tree) = temp_tree("marspot-core");
        touch(&tree.current());
        std::fs::write(tree.current(), b"new-but-broken").unwrap();
        assert!(!tree.rollback_to_prev().unwrap());
        assert!(!tree.current().exists());
        let quar = tree.root.join("quarantine").join("marspot-core");
        assert!(quar.exists());
        assert_eq!(std::fs::read(quar).unwrap(), b"new-but-broken");
    }

    #[test]
    fn finalize_deletes_prev() {
        let (_d, tree) = temp_tree("marspot-core");
        touch(&tree.current());
        touch(&tree.prev());
        tree.finalize_stable().unwrap();
        assert!(tree.current().exists());
        assert!(!tree.prev().exists());
    }
}

#[cfg(test)]
mod tempdir_lite {
    use std::path::{Path, PathBuf};

    pub struct Dir {
        path: PathBuf,
    }

    impl Dir {
        pub fn new() -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let pid = std::process::id();
            let p = std::env::temp_dir().join(format!("marspot-bt-test-{pid}-{n}"));
            std::fs::create_dir_all(&p).unwrap();
            Dir { path: p }
        }
        pub fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

#[cfg(test)]
mod probe_bound_tests {
    use super::can_start;

    /// A candidate that never answers must not hold the caller.
    ///
    /// The caller reads "probe outstanding" as "already handled", so an
    /// unbounded wait here does not merely delay one check — it retires
    /// that pane's self-update for the life of the process, silently.
    ///
    /// The candidate has to genuinely hang.  `/bin/sleep --version`
    /// does not: it rejects the argument and exits at once, taking the
    /// "answered non-zero" path and proving nothing about the bound.
    #[test]
    fn a_candidate_that_never_answers_is_given_up_on() {
        let dir = crate::test_env::TempDir::new("probe-hang");
        let script = dir.join("candidate");
        let grandchild = dir.join("grandchild.pid");
        // The candidate's own child is what a timeout used to leave
        // behind, so the script starts one and says which.
        std::fs::write(
            &script,
            format!("#!/bin/sh\nsleep 60 &\necho $! > {}\nwait\n", grandchild.display()),
        )
        .unwrap();
        std::fs::set_permissions(
            &script,
            <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755),
        )
        .unwrap();

        // Long enough for the script to have written the pid of its
        // child before it is killed, on a busy host too.
        let budget = std::time::Duration::from_secs(3);
        let t0 = std::time::Instant::now();
        let verdict = super::can_start_within(&script, budget);
        let took = t0.elapsed();

        assert!(
            !verdict,
            "a candidate that does not answer is not startable"
        );
        assert!(
            took < budget * 4,
            "gave up after {took:?} against a {budget:?} budget — not a bound"
        );

        let pid: marspot_sys::pid_t = std::fs::read_to_string(&grandchild)
            .expect("the candidate ran far enough to start its child")
            .trim()
            .parse()
            .unwrap();
        // Reparented to launchd once its parent died, which reaps it;
        // until then it can show as a zombie for a moment.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let gone = loop {
            if unsafe { marspot_sys::kill(pid, 0) } != 0 {
                break true;
            }
            if std::time::Instant::now() >= deadline {
                break false;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        if !gone {
            unsafe { marspot_sys::kill(pid, marspot_sys::SIGKILL) };
        }
        assert!(gone, "the candidate's child {pid} outlived the probe that gave up on it");
    }

    /// A candidate that answers non-zero is rejected at once, not
    /// waited out.
    #[test]
    fn a_candidate_that_refuses_is_rejected_immediately() {
        let t0 = std::time::Instant::now();
        assert!(!can_start(std::path::Path::new("/usr/bin/false")));
        assert!(t0.elapsed() < std::time::Duration::from_secs(5));
    }

    /// And a real binary still passes — the bound must not have turned
    /// the check into "always no".
    #[test]
    fn a_working_binary_still_passes() {
        assert!(can_start(std::path::Path::new("/usr/bin/true")));
    }
}
