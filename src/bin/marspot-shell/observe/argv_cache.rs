//! argv of the processes under the panes, cached per process image.

use marspot_term::id_hash::IdMap;
use std::sync::Arc;

use marspot_proc::{self as pidtree, ProcId, ProcRow, ProcTable};

/// argv per process image.
///
/// Keyed by `ProcId` and checked against the kernel's pid version
/// (`proc_image`), which changes at every exec: exec keeps the pid and
/// the start time but replaces the image, a child read between its fork
/// and its exec still carries its parent's argv, and a program that
/// execs itself in place under a new argv keeps its name, its pid and
/// its start time.  When the kernel gives no pid version, the argv
/// already read stands.  One `proc_pidinfo` per look; the argv is read again
/// only for a new image.  Pruned every build to the processes in the
/// newest table, so it is bounded by the live process set.
#[derive(Default)]
pub struct ArgvCache {
    map: IdMap<ProcId, (i32, Arc<[String]>)>,
    reads: u64,
}

impl ArgvCache {
    pub fn get(&mut self, row: &ProcRow) -> Option<Arc<[String]>> {
        // no pid version (exiting, or refused): what was read stands
        let image = pidtree::proc_image(row.pid);
        if let Some((was, argv)) = self.map.get(&row.id())
            && image.is_none_or(|i| i == *was)
        {
            return Some(argv.clone());
        }
        let image = image?;
        self.reads += 1;
        let argv: Arc<[String]> = pidtree::proc_argv(row.pid)?.into();
        // the pid may have been reused, or the process exec'd, between
        // the table and this read
        if pidtree::proc_id(row.pid) != Some(row.id()) || pidtree::proc_image(row.pid) != Some(image) {
            return None;
        }
        self.map.insert(row.id(), (image, argv.clone()));
        Some(argv)
    }

    pub fn prune(&mut self, table: &ProcTable) {
        self.map.retain(|id, _| table.get(id.pid).is_some_and(|r| r.id() == *id));
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    #[cfg(test)]
    pub fn reads(&self) -> u64 {
        self.reads
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::CommandExt;
    use std::time::{Duration, Instant};

    use super::*;

    fn until<T>(mut f: impl FnMut() -> Option<T>) -> Option<T> {
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            if let Some(v) = f() {
                return Some(v);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }

    /// A child held between its fork and its exec reads as its parent;
    /// once it execs a program of the same name it reads as itself.
    #[test]
    fn the_argv_cache_reads_a_child_again_once_it_has_execed() {
        let fifo = std::env::temp_dir().join(format!("mo-argv-exec-{}", std::process::id()));
        let hold = std::env::temp_dir().join(format!("mo-argv-hold-{}", std::process::id()));
        for f in [&fifo, &hold] {
            let _ = std::fs::remove_file(f);
            assert!(std::process::Command::new("/usr/bin/mkfifo").arg(f).status().unwrap().success());
        }
        // after its exec the child blocks in bash itself, opening a fifo
        // nobody writes, and forks nothing: a fork racing the group kill
        // at the end can leave the new process outside the kill
        let script = format!("(read x < {}; exec /bin/bash -c 'read y < {}') & wait", fifo.display(), hold.display());
        let mut cmd = std::process::Command::new("/bin/bash");
        cmd.arg0("claude").args(["-c", &script]).process_group(0);
        let parent = marspot_term::test_env::ChildGuard::group(cmd.spawn().unwrap());
        let pid = parent.id() as i32;
        let held = until(|| ProcTable::take().children(pid).next().cloned());
        let held = held.expect("the forked child shows up");
        let mut cache = ArgvCache::default();
        let before = cache.get(&held).expect("argv of the held child");
        std::fs::write(&fifo, "go\n").unwrap();
        let execed = until(|| pidtree::proc_row(held.pid).filter(|r| r.execed && r.id() == held.id()));
        let after = execed.as_ref().and_then(|r| cache.get(r));
        drop(parent);
        let _ = std::fs::remove_file(&fifo);
        let _ = std::fs::remove_file(&hold);
        assert!(!held.execed, "a fork has not exec'd");
        assert_eq!(before.first().map(String::as_str), Some("claude"), "the fork carries its parent's argv");
        let execed = execed.expect("the child exec'd bash");
        assert_eq!(execed.comm, held.comm, "the same program name before and after the exec");
        assert_eq!(after.as_deref().and_then(|a| a.first()).map(String::as_str), Some("/bin/bash"));
    }

    const IN_PLACE: &str = "observe::argv_cache::tests::a_child_that_execs_itself_in_place";

    /// The child of the test below, this test binary: started as
    /// `first` with `MARK=1`, it execs itself in place as `second` with
    /// `MARK=2` once its fifo is written, then waits to be killed.
    /// Returns at once when the suite runs it.  The kernel keeps the
    /// environment of a system binary from other processes, so the
    /// child cannot be a shell.
    #[test]
    fn a_child_that_execs_itself_in_place() {
        let Some(fifo) = std::env::var_os("ARGV_CACHE_IN_PLACE_FIFO") else { return };
        if std::env::var("MARK").as_deref() == Ok("1") {
            let _ = std::fs::read(&fifo);
            let mut again = std::process::Command::new(std::env::current_exe().unwrap());
            again.arg0("second").args(std::env::args_os().skip(1)).env("MARK", "2");
            panic!("exec: {}", again.exec());
        }
        std::thread::sleep(Duration::from_secs(30));
    }

    /// A process that execs the program it already runs, under a new
    /// argv and environment, keeps its pid, start time and name; both
    /// caches read it again.
    #[test]
    fn an_exec_in_place_into_the_same_program_is_read_again() {
        let fifo = std::env::temp_dir().join(format!("mo-argv-same-{}", std::process::id()));
        let _ = std::fs::remove_file(&fifo);
        assert!(std::process::Command::new("/usr/bin/mkfifo").arg(&fifo).status().unwrap().success());
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.arg0("first").args(["--exact", IN_PLACE, "--nocapture"]).env("ARGV_CACHE_IN_PLACE_FIFO", &fifo).env("MARK", "1");
        cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        let child = marspot_term::test_env::ChildGuard::new(cmd.spawn().unwrap());
        let pid = child.id() as i32;
        let first = until(|| pidtree::proc_row(pid).filter(|_| pidtree::proc_env_value(pid, "MARK").is_some()));
        let first = first.expect("the child exec'd");
        let mut argv = ArgvCache::default();
        let mut env = super::super::EnvCache::default();
        let argv0 = |a: Option<Arc<[String]>>| a.and_then(|a| a.first().cloned());
        let before = (argv0(argv.get(&first)), env.value(&first, "MARK"));
        let image = pidtree::proc_image(pid);
        std::fs::write(&fifo, "go\n").unwrap();
        let moved = until(|| pidtree::proc_image(pid).filter(|i| Some(*i) != image));
        let after_row = pidtree::proc_row(pid);
        let after = (argv0(argv.get(&first)), env.value(&first, "MARK"));
        drop(child);
        let _ = std::fs::remove_file(&fifo);
        assert_eq!(before, (Some("first".to_string()), Some("1".to_string())));
        assert!(moved.is_some(), "the pid version changed at the exec");
        let after_row = after_row.expect("the child still runs");
        assert_eq!(after_row.id(), first.id(), "an exec keeps pid and start time");
        assert_eq!(after_row.comm, first.comm, "the same program name before and after the exec");
        assert_eq!(after, (Some("second".to_string()), Some("2".to_string())));
    }
}
