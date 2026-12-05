//! Signal-mask primitives for the execv handoff.
//!
//! An L3 replaces its own image with `execv` to take an update without
//! restarting the PTY.  Between that call and the new image arming its
//! own SIGTERM handler there are a few milliseconds where the process
//! has no handler at all — and the default action for SIGTERM is to
//! terminate.
//!
//! That window is not theoretical.  On 2026-09-07 one install lost
//! five panes to it: L2 fans SIGTERM out to every reattached L3 when
//! it comes up, install-local fans out again ~350 ms later, and
//! neither knows about the other.  The five that died were exactly the
//! five that execv'd LAST in the first wave, so their unarmed window
//! overlapped the second fan-out.
//!
//! A signal mask survives `execv`, and a signal raised while blocked
//! stays PENDING instead of being lost.  Blocking SIGTERM across the
//! handoff therefore turns "killed mid-swap" into "still pending when
//! the new image is ready", and the new image drops it: it asked for
//! the update that just happened.  Updates now go out once, by the
//! core, as a `SessionUpdate` frame that is harmless to repeat; SIGTERM
//! is only what senders from before that frame use.

/// Block or unblock `SIGTERM` for this process.
pub fn set_sigterm_blocked(block: bool) {
    unsafe {
        let mut set: marspot_sys::sigset_t = std::mem::zeroed();
        marspot_sys::sigemptyset(&mut set);
        marspot_sys::sigaddset(&mut set, marspot_sys::SIGTERM);
        let how = if block { marspot_sys::SIG_BLOCK } else { marspot_sys::SIG_UNBLOCK };
        marspot_sys::sigprocmask(how, &set, std::ptr::null_mut());
    }
}

/// True iff `SIGTERM` is currently blocked for this process.
pub fn sigterm_blocked() -> bool {
    unsafe {
        let mut set: marspot_sys::sigset_t = std::mem::zeroed();
        marspot_sys::sigprocmask(marspot_sys::SIG_BLOCK, std::ptr::null(), &mut set);
        marspot_sys::sigismember(&set, marspot_sys::SIGTERM) == 1
    }
}

static WATCH_W: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

extern "C" fn on_watched(sig: marspot_sys::c_int, info: *mut marspot_sys::siginfo_t, _ctx: *mut marspot_sys::c_void) {
    let fd = WATCH_W.load(std::sync::atomic::Ordering::Relaxed);
    if fd < 0 {
        return;
    }
    // SAFETY: the kernel hands an SA_SIGINFO handler a valid siginfo;
    // write(2) is async-signal-safe and 8 bytes to a pipe are atomic.
    unsafe {
        let from: i32 = (*info).si_pid();
        let mut msg = [0u8; 8];
        msg[..4].copy_from_slice(&sig.to_ne_bytes());
        msg[4..].copy_from_slice(&from.to_ne_bytes());
        marspot_sys::write(fd, msg.as_ptr().cast(), msg.len());
    }
}

/// Call `on_signal(signal, sender pid)` on a thread of its own for each
/// of `sigs` this process receives.  Once per process.
///
/// The sender is the kernel's `si_pid`: the pid that called `kill(2)`.
/// It may already be gone when the thread looks at it.
pub fn watch(
    sigs: &[marspot_sys::c_int],
    mut on_signal: impl FnMut(marspot_sys::c_int, i32) + Send + 'static,
) -> std::io::Result<()> {
    let mut fds = [0i32; 2];
    // SAFETY: plain libc calls on descriptors this function just made.
    crate::spawn_gate::creating(|| unsafe {
        if marspot_sys::pipe(fds.as_mut_ptr()) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        for fd in fds {
            marspot_sys::fcntl(fd, marspot_sys::F_SETFD, marspot_sys::FD_CLOEXEC);
        }
        Ok(())
    })?;
    let (r_fd, w_fd) = (fds[0], fds[1]);
    WATCH_W.store(w_fd, std::sync::atomic::Ordering::Relaxed);
    crate::threads::Builder::new().name("signal-watcher".to_string()).spawn(move || {
        let mut msg = [0u8; 8];
        // SAFETY: reads into a buffer of the length passed.
        while unsafe { marspot_sys::read(r_fd, msg.as_mut_ptr().cast(), msg.len()) } == msg.len() as isize {
            let sig = i32::from_ne_bytes([msg[0], msg[1], msg[2], msg[3]]);
            let from = i32::from_ne_bytes([msg[4], msg[5], msg[6], msg[7]]);
            on_signal(sig, from);
        }
    })?;
    for &sig in sigs {
        // SAFETY: installs a handler that only calls write(2).
        unsafe {
            let mut sa: marspot_sys::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_watched as *const () as usize;
            marspot_sys::sigemptyset(&mut sa.sa_mask);
            sa.sa_flags = marspot_sys::SA_RESTART | marspot_sys::SA_SIGINFO;
            if marspot_sys::sigaction(sig, &sa, std::ptr::null_mut()) != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
    }
    Ok(())
}

/// `TERM` for `SIGTERM` and so on; the number for anything else.
pub fn name(sig: marspot_sys::c_int) -> String {
    match sig {
        marspot_sys::SIGTERM => "TERM".to_string(),
        marspot_sys::SIGHUP => "HUP".to_string(),
        marspot_sys::SIGINT => "INT".to_string(),
        n => n.to_string(),
    }
}

/// The executable name of a signal's sender, `?` once it is gone.
pub fn sender_name(pid: i32) -> String {
    crate::platform::pid_exe_name(pid).unwrap_or_else(|| "?".to_string())
}

/// Record under `tag` who sends this process SIGTERM, SIGHUP or SIGINT,
/// then die of the signal exactly as a process without a handler does.
pub fn log_fatal_senders(tag: &'static str) {
    let watching = watch(&[marspot_sys::SIGTERM, marspot_sys::SIGHUP, marspot_sys::SIGINT], move |sig, from| {
        crate::lx_event!(
            tag,
            "ending on a signal",
            sig = name(sig),
            from_pid = from,
            from = sender_name(from)
        );
        // SAFETY: restores the default action and re-sends the signal
        // to this process, so the exit status is the signal's.
        unsafe {
            marspot_sys::signal(sig, marspot_sys::SIG_DFL);
            marspot_sys::kill(marspot_sys::getpid(), sig);
        }
    });
    if let Err(e) = watching {
        crate::lx_warn!("signals.watch_failed", &format!("{e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `the_log_names_who_ended_the_process` runs as its child.
    #[test]
    #[ignore = "a helper process, not a test"]
    fn helper_logs_senders_and_waits() {
        if std::env::var_os("MARSPOT_TEST_SIGNAL_HELPER").is_none() {
            return;
        }
        crate::logx::init("test");
        log_fatal_senders("T_SIGNAL");
        println!("ready");
        std::thread::sleep(std::time::Duration::from_secs(30));
    }

    /// What L1 and L2 do: the signal still ends the process as a signal,
    /// and the log says which one and who sent it.
    #[test]
    fn the_log_names_who_ended_the_process() {
        use std::io::BufRead;
        use std::os::unix::process::ExitStatusExt;
        let sandbox = crate::test_env::sandbox_state_dir();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["signals::tests::helper_logs_senders_and_waits", "--exact", "--ignored", "--nocapture"])
            .env("MARSPOT_TEST_SIGNAL_HELPER", "1")
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let out = std::io::BufReader::new(child.stdout.take().unwrap());
        assert!(out.lines().any(|l| l.unwrap().contains("ready")), "the helper armed its watcher");
        // SAFETY: signals the child this test just started.
        unsafe { marspot_sys::kill(child.id() as i32, marspot_sys::SIGTERM) };
        assert_eq!(child.wait().unwrap().signal(), Some(marspot_sys::SIGTERM), "it died of the signal");
        let log = std::fs::read_to_string(sandbox.path().join("logs/marspot.log")).unwrap();
        let line = log.lines().find(|l| l.contains("\tT_SIGNAL\t")).expect("the signal is logged");
        assert!(line.contains("sig=TERM"), "{line}");
        assert!(line.contains(&format!("from_pid={}", std::process::id())), "{line}");
    }

    /// One test for the whole watcher: its pipe is one per process.
    #[test]
    fn a_watched_signal_carries_its_sender() {
        let (tx, rx) = std::sync::mpsc::channel();
        watch(&[marspot_sys::SIGUSR1], move |sig, from| tx.send((sig, from)).unwrap()).unwrap();
        let me = std::process::id().to_string();
        let mut child =
            std::process::Command::new("/bin/kill").args(["-USR1", &me]).spawn().unwrap();
        let (sig, from) = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert_eq!(sig, marspot_sys::SIGUSR1);
        assert_eq!(from, child.id() as i32, "the sender is the process that called kill");
        child.wait().unwrap();
        assert_eq!(name(marspot_sys::SIGHUP), "HUP");
        assert!(!sender_name(std::process::id() as i32).is_empty());
    }

    #[test]
    fn blocking_is_observable_and_reversible() {
        assert!(!sigterm_blocked());
        set_sigterm_blocked(true);
        assert!(sigterm_blocked());
        set_sigterm_blocked(false);
        assert!(!sigterm_blocked());
    }
}
