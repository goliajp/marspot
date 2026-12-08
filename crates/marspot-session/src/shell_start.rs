//! A cold start: the socket first, then the pane's shell.
//!
//! The socket and the entry come first so the core's budget for this
//! process measures this process (`session_start::BOOT`); the shell's
//! start, which waits on a trampoline the system may hold, has a budget
//! of its own.  Until the shell is up the entry names no shell pid (0,
//! which every reader takes as "not yet") and the loop does not run, so
//! the core, which waits for the first frame, keeps the pane starting.
//! A shell that does not start is told to the first client, the core
//! waiting on its spawn, as the cause of the failed start.

use std::sync::mpsc::{Receiver, Sender};
use std::time::Instant;

use marspot_term::session_start;
use marspot_term::{lx_error, lx_event};

use crate::SessionEvent;
use crate::local_session::LocalSession;
use crate::uds_server::SessionListener;

/// Bind, register, start the shell and apply a saved screen; exits the
/// process on a failure, after saying it.  `shadow` is the parent the
/// core named, which leaves as the one registered.
pub(crate) fn cold<W>(
    id: u64,
    (cols, rows): (u16, u16),
    shadow: &mut crate::shadow::ShadowCfg,
    wake: W,
    ev: (&Sender<SessionEvent>, &Receiver<SessionEvent>),
) -> (LocalSession, SessionListener)
where
    W: Fn() + Send + 'static,
{
    let home = std::env::var("HOME").unwrap_or_default();
    let shm_name = std::env::var("MARSPOT_SHM_NAME").unwrap_or_default();
    let bind = |parent| SessionListener::bind(id, cols, rows, &home, &shm_name, 0, parent, ev.0.clone());
    // a pane whose parent cannot be checked does not start: started
    // unchecked it could make a third level, started as a top pane it
    // would be a pane with no window that nothing ends
    let (bound, registered) = crate::shadow_levels::register_first(id, *shadow, bind).unwrap_or_else(|e| {
        lx_error!("session.local.shadow_levels_lock_failed", &format!("{e}"), session_id = id, parent = shadow.parent);
        std::process::exit(1);
    });
    *shadow = registered;
    let listener = bound.unwrap_or_else(|e| {
        lx_error!("session.local.uds_bind_failed", &format!("{e}"));
        std::process::exit(1);
    });
    let bound = Instant::now();
    lx_event!("L3_OWNS_PTY", "starting the pane's shell", session_id = id, cols = cols, rows = rows);
    // an initial cwd from the core is the user's saved directory; empty
    // is $HOME
    let initial_cwd = std::env::var("MARSPOT_INITIAL_CWD").unwrap_or_default();
    let mut local = match LocalSession::spawn(id, cols, rows, &initial_cwd, wake) {
        Ok(l) => l,
        Err(e) => failed(&format!("{e}"), listener, ev.1, bound),
    };
    if let Err(e) = record_shell(id, local.child_pid()) {
        failed(&format!("its shell started but could not be registered: {e}"), listener, ev.1, bound);
    }
    crate::resurrect::cold_snapshot(id, &mut local, (cols, rows));
    (local, listener)
}

/// The entry, written at the bind with no shell, names it now.
fn record_shell(id: u64, pid: i32) -> std::io::Result<()> {
    use marspot_term::session_registry::{read_session_entry, rewrite_session_entry};
    let mut entry = read_session_entry(id)?;
    entry.shell_child_pid = pid;
    rewrite_session_entry(&entry)
}

/// The shell did not start: log it, give the cause to the first client,
/// whether connected already or within the core's budget from the bind
/// (it has stopped waiting after that), and exit.  The directory stays,
/// as after any session that ended abnormally; the socket goes.
fn failed(cause: &str, listener: SessionListener, ev: &Receiver<SessionEvent>, bound: Instant) -> ! {
    lx_error!("session.local.spawn_failed", cause);
    let end = bound + session_start::BOOT;
    while let Ok(event) = ev.recv_timeout(end.saturating_duration_since(Instant::now())) {
        if let SessionEvent::NewClient(mut stream) = event {
            let frame = session_start::shell_failed_frame(&format!("the pane's shell did not start: {cause}"));
            let _ = frame.write_to(&mut stream);
            break;
        }
    }
    drop(listener);
    std::process::exit(1);
}
