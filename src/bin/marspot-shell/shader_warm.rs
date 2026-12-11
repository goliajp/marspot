//! Having a staged core compile its shaders before it is promoted.
//!
//! The system keeps compiled shaders per binary.  A core that has never
//! run compiles them from source at its start (70 ms measured), and at
//! an update that start is the stretch where no core is drawing.  The
//! staged binary is run once with `--warm-shaders` while the old core
//! is still serving, so the swap finds them compiled.

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use marspot::{lx_event, lx_warn};

/// A compile is tens of milliseconds; past this the system is not
/// answering, and the update goes on without the warm-up.
const WARM_TIMEOUT: Duration = Duration::from_secs(10);

/// Whether the staged core starts, and, when it does, its shaders
/// compiled ahead of the swap.  The warm-up cannot fail an update: a
/// core that starts is promoted whether or not it warmed.
pub(crate) fn can_start_warmed(bin: &Path) -> bool {
    let starts = marspot::binary_tree::can_start(bin);
    if starts && version_of(bin).is_some_and(|v| v >= FIRST_THAT_WARMS) {
        warm(bin, WARM_TIMEOUT);
    }
    starts
}

/// The first core that answers `--warm-shaders`.  An older one takes
/// the argument for none and starts up as a core would: it opens the
/// log, finds no surface to draw to and panics into it.  A staged core
/// can be older than this shell (a downgrade), so it is asked for its
/// version first.
const FIRST_THAT_WARMS: [u32; 3] = [0, 12, 512];

/// What `bin --version` prints, as numbers.  Asked of a binary that has
/// just answered the same question for the start probe.
fn version_of(bin: &Path) -> Option<[u32; 3]> {
    let out = marspot_term::launch::output_quiet(Command::new(bin)
        .arg("--version")
        .env("MARSPOT_NO_REDIRECT", "1"))
        .ok()?;
    parse_version(&String::from_utf8_lossy(&out.stdout))
}

fn parse_version(printed: &str) -> Option<[u32; 3]> {
    let mut parts = printed.trim().split('.').map(|p| p.parse::<u32>().ok());
    let v = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(v)
}

/// Run `bin --warm-shaders` to its end, or kill it at `timeout`.  Runs
/// on the probe's thread; leaves no process behind either way.
fn warm(bin: &Path, timeout: Duration) {
    warm_until(bin, |elapsed| elapsed >= timeout);
}

/// [`warm`] with the moment to give up as a condition on the time
/// since the spawn, polled while the child runs.
fn warm_until(bin: &Path, give_up: impl Fn(Duration) -> bool) {
    let t0 = Instant::now();
    let spawned = marspot_term::launch::spawn(Command::new(bin)
        .arg("--warm-shaders"), &marspot_term::launch::Opts { stdin: marspot_term::launch::Io::Null, stdout: marspot_term::launch::Io::Piped, stderr: marspot_term::launch::Io::Null, pgroup: Some(0), ..Default::default() });
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            lx_warn!("update.shader_warm.spawn_failed", &format!("{}: {e}", bin.display()));
            return;
        }
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) if !give_up(t0.elapsed()) => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                // not yet reaped, so the group id is still this child's
                // SAFETY: a signal to a process group this thread made
                unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) };
                let _ = child.wait();
                break None;
            }
        }
    };
    let mut printed = String::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = std::io::Read::read_to_string(&mut out, &mut printed);
    }
    match status {
        Some(st) if st.success() => lx_event!(
            "UPDATE_SHADER_WARM",
            "the staged core compiled its shaders ahead of the swap",
            took_ms = t0.elapsed().as_millis() as u64,
            library_pipelines_us = printed.trim()
        ),
        Some(st) => lx_warn!("update.shader_warm.failed", &format!("{} answered {st}", bin.display())),
        None => lx_warn!("update.shader_warm.timed_out", &format!("{} was stopped after {:?}", bin.display(), t0.elapsed())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn script(name: &str, body: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("marspot-warm-{}-{name}", std::process::id()));
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// A candidate that never answers is stopped at the bound, with
    /// whatever it started, and nothing is left running.
    #[test]
    fn a_warm_up_that_hangs_is_stopped_with_its_children() {
        stopped_with_its_children("hang", "");
    }

    /// The same when the candidate is slow to start what it starts:
    /// the stop then comes after the bound, never before the child.
    #[test]
    fn a_warm_up_slow_to_start_its_child_is_stopped_with_it() {
        stopped_with_its_children("slow", "sleep 0.5\n");
    }

    /// The candidate writes its child's pid; the stop waits for that
    /// write as well as for the bound, so under load the script cannot
    /// be killed before it has started the child the test looks for.
    /// Nothing here is a wall-clock budget: a killed group can take
    /// seconds to leave the process table on a loaded machine.
    fn stopped_with_its_children(name: &str, before: &str) {
        let marker = std::env::temp_dir().join(format!("marspot-warm-{}-{name}-pid", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let bin = script(name, &format!("{before}sleep 600 &\necho $! > {m}.w\nmv {m}.w {m}\nwait", m = marker.display()));
        let bound = Duration::from_millis(300);
        let polls_after_stop = std::cell::Cell::new(None::<u32>);
        warm_until(&bin, |elapsed| {
            if let Some(n) = polls_after_stop.get() {
                polls_after_stop.set(Some(n + 1));
                return true;
            }
            // the ceiling turns a marker that never comes into a clean
            // failure at the read below instead of a 600 s hang
            let stop = (elapsed >= bound && marker.exists()) || elapsed >= Duration::from_secs(20);
            if stop {
                polls_after_stop.set(Some(0));
            }
            stop
        });
        assert_eq!(polls_after_stop.get(), Some(0), "the candidate ended on its own, or was not stopped when told to");
        let grandchild: i32 = std::fs::read_to_string(&marker).unwrap().trim().parse().unwrap();
        // the group is killed; the orphaned child is reaped by launchd in
        // its own time, so wait for that rather than for a fixed span
        let deadline = Instant::now() + Duration::from_secs(30);
        // SAFETY: signal 0 only asks whether the process exists
        while unsafe { libc::kill(grandchild, 0) } == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        // SAFETY: as above
        let gone = unsafe { libc::kill(grandchild, 0) } != 0;
        let _ = std::fs::remove_file(&bin);
        let _ = std::fs::remove_file(&marker);
        assert!(gone, "the candidate's own child {grandchild} is still running");
    }

    /// `warm` itself gives up on a candidate that never answers, at its
    /// bound, and leaves the candidate gone.
    #[test]
    fn warm_gives_up_on_a_candidate_that_never_answers() {
        let marker = std::env::temp_dir().join(format!("marspot-warm-{}-bound-pid", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let bin = script("bound", &format!("echo $$ > {m}.w\nmv {m}.w {m}\nexec sleep 600", m = marker.display()));
        warm(&bin, Duration::from_millis(300));
        // under load the candidate may be stopped before it wrote its pid;
        // then there is nothing of it to look for
        if let Some(pid) = std::fs::read_to_string(&marker).ok().and_then(|s| s.trim().parse::<i32>().ok()) {
            let deadline = Instant::now() + Duration::from_secs(30);
            // SAFETY: signal 0 only asks whether the process exists
            while unsafe { libc::kill(pid, 0) } == 0 && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            // SAFETY: as above
            assert!(unsafe { libc::kill(pid, 0) } != 0, "the candidate {pid} is still running");
        }
        let _ = std::fs::remove_file(&bin);
        let _ = std::fs::remove_file(&marker);
    }

    /// A candidate that fails its warm-up is still one that starts.
    #[test]
    fn a_failed_warm_up_does_not_fail_the_candidate() {
        let marker = std::env::temp_dir().join(format!("marspot-warm-{}-asked", std::process::id()));
        let bin = script("fail", &format!("[ \"$1\" = --version ] && echo 0.12.99999 && exit 0\n: > {}\nexit 3", marker.display()));
        let ok = can_start_warmed(&bin);
        let asked = std::fs::remove_file(&marker).is_ok();
        let _ = std::fs::remove_file(&bin);
        assert!(asked, "the candidate was never asked to warm up");
        assert!(ok);
    }

    /// A core from before the warm-up would start up for real on the
    /// argument: it is not run with it.
    #[test]
    fn a_core_from_before_the_warm_up_is_not_asked() {
        let marker = std::env::temp_dir().join(format!("marspot-warm-{}-old-asked", std::process::id()));
        let bin = script("old", &format!("[ \"$1\" = --version ] && echo 0.12.491 && exit 0\n: > {}", marker.display()));
        let ok = can_start_warmed(&bin);
        let asked = std::fs::remove_file(&marker).is_ok();
        let _ = std::fs::remove_file(&bin);
        assert!(ok);
        assert!(!asked, "an older core was run with an argument it does not know");
    }

    #[test]
    fn a_version_is_three_numbers() {
        assert_eq!(parse_version("0.12.510\n"), Some([0, 12, 510]));
        assert!([0, 12, 512] >= FIRST_THAT_WARMS && [0, 12, 511] < FIRST_THAT_WARMS && [0, 13, 0] > FIRST_THAT_WARMS);
        assert_eq!(parse_version(""), None);
        assert_eq!(parse_version("0.12"), None);
        assert_eq!(parse_version("0.12.x"), None);
        assert_eq!(parse_version("0.12.5.1"), None);
    }
}
