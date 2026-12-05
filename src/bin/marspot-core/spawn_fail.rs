//! An L3 that never answered: what became of its process, then its end.

use super::*;

/// Ends `child`, an L3 that never registered or answered, and returns
/// `e` with what the process had done by then: exited (and how), or
/// still running.  The two point at different causes, a boot that died
/// against one too slow for the budget, and a timeout alone says neither.
pub(super) fn l3_never_answered(child: marspot_term::launch::Child, e: std::io::Error, session_id: u64) -> std::io::Error {
    end("core.l3.uds_connect_failed", child, e, session_id)
}

/// Ends `child`, an L3 that answered but whose shell did not start, and
/// returns `e`, which carries the cause the L3 gave when it gave one,
/// with what the process had done by then.
pub(super) fn shell_never_started(child: marspot_term::launch::Child, e: std::io::Error, session_id: u64) -> std::io::Error {
    end("core.l3.shell_never_started", child, e, session_id)
}

fn end(event: &str, mut child: marspot_term::launch::Child, e: std::io::Error, session_id: u64) -> std::io::Error {
    // the pid ties the error to what the system logged about the process
    let pid = child.id();
    let state = match child.try_wait() {
        Ok(Some(status)) => format!("the L3 (pid {pid}) had exited ({status})"),
        Ok(None) => format!("the L3 (pid {pid}) was still running"),
        Err(w) => format!("the state of the L3 (pid {pid}) is unknown ({w})"),
    };
    lx_error!(event, &format!("{e}; {state}"), session_id = session_id, pid = pid);
    // Child's drop neither kills nor reaps: without this the L3 lives
    // on as an orphan with its pty
    let _ = child.kill();
    let _ = child.wait();
    std::io::Error::new(e.kind(), format!("{e}; {state}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_l3_that_never_answered_says_whether_it_had_exited() {
        let launch = |cmd: &mut std::process::Command| marspot_term::launch::spawn(cmd, &Default::default()).unwrap();
        let child = launch(std::process::Command::new("/bin/sh").args(["-c", "exit 3"]));
        // wait for its exit and leave it unreaped, for the function to see
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let r = unsafe { libc::waitid(libc::P_PID, child.id(), &mut info, libc::WEXITED | libc::WNOWAIT) };
        assert_eq!(r, 0);
        let e = std::io::Error::new(std::io::ErrorKind::TimedOut, "never registered");
        let pid = child.id();
        let got = l3_never_answered(child, e, 1);
        assert_eq!(got.kind(), std::io::ErrorKind::TimedOut);
        assert!(got.to_string().contains(&format!("(pid {pid}) had exited (exit status: 3)")), "{got}");

        let child = launch(std::process::Command::new("/bin/sleep").arg("30"));
        let e = std::io::Error::new(std::io::ErrorKind::TimedOut, "never registered");
        let got = l3_never_answered(child, e, 2);
        assert!(got.to_string().contains("still running"), "{got}");
    }
}
