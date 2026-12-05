//! Starting a core process, sending to it and tearing it down.

use super::*;

/// [`ShellApp::send`] on the parts of the shell it uses, for callers
/// that hold another field of the shell mutably.
pub(super) fn send_to(
    pump: Option<&pump::Pump>,
    active: Option<&CoreConn>,
    msg_type: MsgType,
    payload: &[u8],
) -> bool {
    // whatever the core is sent, short of a ping, is something happening
    if let Some(p) = pump.filter(|_| msg_type != MsgType::Ping) {
        p.touch();
    }
    active.is_some_and(|conn| conn.send(msg_type, payload))
}

/// The control socket pair, both ends close-on-exec, so the core never
/// inherits the shell's end of its own control socket: holding both ends,
/// fd 3 would never see EOF when the shell dies and the core with its
/// whole L3 tree would orphan instead of exiting. A pending core spawned
/// during a dual-core update likewise does not inherit the active core's
/// end. Made under the spawn gate: there is no SOCK_CLOEXEC, and a child
/// another thread started between socketpair and fcntl would take both
/// ends along. `between` runs while the ends are not yet marked.
pub(super) fn control_pair(between: impl FnOnce(&[RawFd; 2])) -> std::io::Result<[RawFd; 2]> {
    marspot_term::spawn_gate::creating(|| {
        let mut sp = [0i32; 2];
        if unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, sp.as_mut_ptr()) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        between(&sp);
        for fd in sp {
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
            if flags >= 0 {
                unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
            }
        }
        Ok(sp)
    })
}

impl ShellApp {
    pub(super) fn shutdown_active(&mut self, reason: &'static str, why: Retire) {
        match self.active.take() { Some(conn) => {
            let pid = conn.child.as_ref().map(|c| c.id()).unwrap_or(0);
            lx_event!(
                "ACTIVE_SHUTDOWN",
                "tearing down active core",
                reason = reason,
                pid = pid
            );
            conn.shutdown(why);
            core_conn::set_core(None);
        } _ => {
            // No-op path is still worth logging — it tells us a
            // shutdown was requested when no core was live (race
            // between supervisor signals).
            lx_debug!(
                "shell.shutdown_active.noop",
                "shutdown_active called but slot was empty",
                reason = reason
            );
        }}
    }

    /// Record a CORE_SPAWN into the rolling ring and flag a
    /// boot-loop alarm if the ring's 30 s window now holds ≥3 boots.
    /// Cheap O(N) on a VecDeque bounded at 16 — the loop check is
    /// already paying VecDeque ops to maintain the ring; the
    /// occasional WARN is dwarfed by everything else in `poll_supervisor`.
    pub(super) fn record_core_boot(&mut self) {
        self.core_generation = self.core_generation.saturating_add(1);
        ownership::log_sessions();
        let now = Instant::now();
        let window = std::time::Duration::from_secs(30);
        let cutoff = now - window;
        while self
            .core_boot_ring
            .front()
            .map(|t| *t < cutoff)
            .unwrap_or(false)
        {
            self.core_boot_ring.pop_front();
        }
        self.core_boot_ring.push_back(now);
        // Cap the ring even if eviction lags (defensive).
        while self.core_boot_ring.len() > 16 {
            self.core_boot_ring.pop_front();
        }
        let count = self.core_boot_ring.len();
        if count >= 3 {
            lx_event!(
                "CORE_BOOT_LOOP",
                "core respawn loop detected — see CORE_SPAWN/CORE_EXIT timeline",
                count = count,
                window_s = 30
            );
            sup_log::log(
                "CORE_BOOT_LOOP",
                &format!("count={count} window_s=30"),
            );
        }
    }

    /// True when the active core has a live child process.  False
    /// before the first spawn, in the crash→respawn gap, and after a
    /// HELLO mismatch kill (where the conn lingers but `child` is gone).
    pub(super) fn core_alive(&self) -> bool {
        self.active
            .as_ref()
            .and_then(|c| c.child.as_ref())
            .is_some()
    }

    /// Send a frame to the active core.  Input, resize, ping, and
    /// focus all target `active` only — a `pending` core on probation
    /// receives none of them (it rebuilds independently from shelld).
    pub(super) fn send(&self, msg_type: MsgType, payload: impl AsRef<[u8]>) {
        send_to(self.pump.as_ref(), self.active.as_ref(), msg_type, payload.as_ref());
    }

    /// [`Self::send`], saying whether a core took the frame.
    pub(super) fn send_told(&self, msg_type: MsgType, payload: impl AsRef<[u8]>) -> bool {
        send_to(self.pump.as_ref(), self.active.as_ref(), msg_type, payload.as_ref())
    }

    /// Spawn a core process rendering into `surface_id` and return the
    /// `CoreConn` (HELLO already sent on its own socket).  Returns
    /// `None` on any spawn failure.  The caller decides whether the new
    /// core becomes `active` (boot / restart) or `pending` (an update on
    /// probation) — this fn touches neither slot.
    pub(super) fn spawn_core(
        &self,
        front_id: u32,
        back_id: u32,
        w_phys: usize,
        h_phys: usize,
        scale: f64,
    ) -> Option<CoreConn> {
        // Resolve via the supervisor binary tree:
        //   1. MARSPOT_CORE_BIN env override (full path or sibling
        //      name — useful in dev / when pointing at an alt core).
        //   2. `~/Library/Caches/marspot/binaries/current/marspot-core`
        //      if a prior silent update has staged one.
        //   3. Sibling of `marspot-shell` (dev / first-run install).
        let exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => {
                lx_error!("shell.current_exe_failed", &format!("{e}"));
                return None;
            }
        };
        let core_bin = self.binaries.resolve_runnable(&exe);

        // Create the bidirectional control socket BEFORE spawn so the
        // child can inherit one end as fd 3: parent_fd keeps the shell's
        // side; child_fd gets dup2'd to 3 in pre_exec, then closed in the
        // parent after spawn returns.
        let [parent_fd, child_fd] = match control_pair(|_| {}) {
            Ok(pair) => pair,
            Err(e) => {
                lx_error!("shell.socketpair_failed", &format!("{e}"));
                return None;
            }
        };

        lx_info!(
            "shell.core.spawning",
            "spawning marspot-core",
            bin = core_bin.display(),
            front_id = front_id,
            back_id = back_id,
            w = w_phys,
            h = h_phys,
            scale = scale,
            control_fd = DEFAULT_CONTROL_FD
        );
        let mut cmd = Command::new(&core_bin);
        cmd.env(ENV_SURFACE_ID, front_id.to_string())
            .env(ENV_SURFACE_ID_BACK, back_id.to_string())
            .env(ENV_SURFACE_WIDTH, w_phys.to_string())
            .env(ENV_SURFACE_HEIGHT, h_phys.to_string())
            .env(ENV_SURFACE_SCALE, scale.to_string())
            .env(ENV_CONTROL_FD, DEFAULT_CONTROL_FD.to_string())
            .env(marspot::ui::system::macos::icons::FROM_SHELL_ENV, "1");
        marspot_term::exec_contract::sweep_env(marspot_term::exec_contract::ExecKind::CoreSpawn, &mut cmd);
        let close_limit = marspot_term::inherited_fds::close_limit();
        // SAFETY: pre_exec runs in the forked child between fork and
        // exec.  Only async-signal-safe libc calls are allowed; we
        // only use dup2/close/fcntl which are all on the AS-safe list.
        unsafe {
            cmd.pre_exec(move || {
                if child_fd != DEFAULT_CONTROL_FD {
                    if libc::dup2(child_fd, DEFAULT_CONTROL_FD) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    libc::close(child_fd);
                }
                // Strip CLOEXEC so the core sees fd 3 after exec.
                let flags = libc::fcntl(DEFAULT_CONTROL_FD, libc::F_GETFD);
                if flags >= 0 {
                    libc::fcntl(
                        DEFAULT_CONTROL_FD,
                        libc::F_SETFD,
                        flags & !libc::FD_CLOEXEC,
                    );
                }
                // the control socket is the one descriptor the core is meant to have
                marspot_term::inherited_fds::close_inherited(close_limit, &[DEFAULT_CONTROL_FD]);
                Ok(())
            });
        }
        match marspot_term::spawn_gate::spawn(&mut cmd) {
            Ok(child) => {
                let pid = child.id();
                lx_event!(
                    "CORE_SPAWN",
                    "spawned marspot-core",
                    pid = pid,
                    bin = core_bin.display()
                );
                sup_log::log(
                    "CORE_SPAWN",
                    &format!("pid={pid} bin={}", core_bin.display()),
                );
                // Parent no longer needs the child end.
                unsafe { libc::close(child_fd) };
                // Wrap the parent end as a UnixStream we can write
                // frames to from any callback.
                let stream = unsafe { UnixStream::from_raw_fd(parent_fd) };
                // a socket option: it holds for the frame layer's clone too
                if let Err(e) = core_conn::bound_writes(&stream) {
                    lx_warn!("shell.control_stream.no_write_timeout", &format!("{e}"));
                }
                let stalled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                core_conn::set_core(stream.try_clone().ok().map(|s| (s, std::sync::Arc::clone(&stalled))));
                let reader_stream = match stream.try_clone() {
                    Ok(s) => s,
                    Err(e) => {
                        lx_error!(
                            "shell.control_stream.try_clone_failed",
                            &format!("{e}")
                        );
                        let mut child = child;
                        let _ = child.kill();
                        let _ = child.wait();
                        return None;
                    }
                };

                // Spawn the reader thread.  Decodes frames into
                // ShellInbox messages, hands them to the main thread
                // via mpsc + `EventProxy::wake`.
                let (tx, rx): (Sender<ShellInbox>, Receiver<ShellInbox>) = mpsc::channel();
                let proxy = self.proxy.clone();
                marspot_term::threads::spawn(move || control_reader_loop(reader_stream, tx, proxy));

                // Liveness handshake bookkeeping — a fresh core gets a
                // fresh probe window.  Nonce starts at 0 (bumped to 1
                // before the first ping); this conn's reader owns its
                // own channel, so a previous core's Pong can't alias it.
                let now = Instant::now();
                let conn = CoreConn {
                    child: Some(child),
                    control_tx: Mutex::new(stream),
                    control_rx: rx,
                    hello_acked: false,
                    paced: false,
                    early_ready: Vec::new(),
                    spawned_at: now,
                    next_ping_at: now + PING_INTERVAL,
                    last_ping_nonce: 0,
                    last_pong_at: now, // freebie until first ping
                    stalled,
                    version: None,
                };

                // Send HELLO on this core's own socket so it can echo
                // HelloAck — this works whether the conn ends up active
                // or pending.
                // before the Hello: see `shell_proto::frame_pace`
                conn.send(MsgType::FramePace, &[]);
                conn.send(MsgType::Hello, &encode_hello(PROTO_VERSION));
                Some(conn)
            }
            Err(e) => {
                lx_error!("shell.core.spawn_failed", &format!("{e}"));
                unsafe {
                    libc::close(parent_fd);
                    libc::close(child_fd);
                }
                None
            }
        }
    }
}

#[cfg(test)]
#[path = "core_spawn_tests.rs"]
mod tests;
