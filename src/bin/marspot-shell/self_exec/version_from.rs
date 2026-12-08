//! The version line of a core retired for an update, taken to the core
//! that replaces it, which shows in its toolbar what it updated from.
//!
//! A core says the line it runs after its handshake (`CoreVersion`) and
//! the shell keeps it on the core's connection.  Retiring the core for an
//! update keeps that line; the next core to finish its handshake is told
//! it (`VersionFrom`).  When the shell replaces its own image for an
//! update, the line goes along in [`ENV`] and the new image tells its
//! first core.  A core restarted after a crash is told nothing.  A core
//! from before the messages says nothing and is told nothing it reads.

use std::sync::Mutex;

use marspot::shell_proto::{decode_version_line, encode_version_line, MsgType};

use crate::{CoreConn, Retire, ShellApp};

/// The line, from the image before this one across a self update.
pub(crate) const ENV: &str = "MARSPOT_UPDATED_FROM";

static HANDED: Mutex<Option<String>> = Mutex::new(None);

/// Take the line the image before this one handed over out of the
/// environment, so no child carries it.  Before any thread is started.
pub(crate) fn take_env() {
    let Some(v) = std::env::var_os(ENV) else { return };
    // SAFETY: single-threaded, before any thread is started
    unsafe { std::env::remove_var(ENV) };
    *HANDED.lock().unwrap_or_else(|e| e.into_inner()) = decode_version_line(v.as_encoded_bytes()).ok();
}

/// The line taken by [`take_env`], once.
pub(crate) fn handed_over() -> Option<String> {
    HANDED.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// What is kept when `active` is retired for an update: the line it
/// said it runs, or else what was kept already.
pub(crate) fn kept_on_retire(active: Option<&CoreConn>, kept: Option<String>) -> Option<String> {
    active.and_then(|c| c.version.clone()).or(kept)
}

/// Tell `core`, which finished its handshake, the line kept, if one is.
pub(crate) fn tell(core: &CoreConn, kept: &mut Option<String>) {
    if let Some(line) = kept.take() {
        core.send(MsgType::VersionFrom, &encode_version_line(&line));
    }
}

impl ShellApp {
    /// Retire the active core for an update, keeping the version line
    /// it said it runs for the core after it.
    pub(crate) fn retire_for_update(&mut self, reason: &'static str) {
        self.version_from = kept_on_retire(self.active.as_ref(), self.version_from.take());
        self.shutdown_active(reason, Retire::Live);
    }

    /// The active core finished its handshake: tell it the line of the
    /// core it replaced, when there is one.
    pub(crate) fn send_version_from(&mut self) {
        if let Some(c) = self.active.as_ref() {
            tell(c, &mut self.version_from);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use marspot::shell_proto::Frame;
    use std::os::unix::net::UnixStream;
    use std::time::Instant;

    const OLD: &str = "0.23.0 (core 0.12.900)";

    fn conn(stream: UnixStream, version: Option<&str>) -> CoreConn {
        let now = Instant::now();
        CoreConn {
            child: None,
            control_tx: Mutex::new(stream),
            control_rx: marspot_chan::channel().1,
            hello_acked: true,
            paced: true,
            early_ready: Vec::new(),
            spawned_at: now,
            next_ping_at: now,
            last_ping_nonce: 0,
            last_pong_at: now,
            stalled: Default::default(),
            version: version.map(str::to_string),
        }
    }

    /// What reached the far end of a core's socket, the socket closed.
    fn frames(mut theirs: UnixStream) -> Vec<Frame> {
        std::iter::from_fn(|| Frame::read_from(&mut theirs).ok().flatten()).collect()
    }

    /// A core retired for an update leaves the line it said it runs,
    /// and the next core to finish its handshake is told it, once.
    #[test]
    fn the_retired_cores_line_reaches_the_next_core_once() {
        let (a, _keep) = UnixStream::pair().unwrap();
        let mut kept = kept_on_retire(Some(&conn(a, Some(OLD))), None);
        assert_eq!(kept.as_deref(), Some(OLD));
        let (ours, theirs) = UnixStream::pair().unwrap();
        let next = conn(ours, None);
        tell(&next, &mut kept);
        tell(&next, &mut kept);
        drop(next);
        let got = frames(theirs);
        assert_eq!(got.len(), 1, "told {} times", got.len());
        assert_eq!(got[0].msg_type, MsgType::VersionFrom);
        assert_eq!(decode_version_line(&got[0].payload).unwrap(), OLD);
    }

    /// The core-only update as the shell walks it: the active core says
    /// its line, is retired for the update, and the core after it is
    /// told that line once its handshake is done.
    #[test]
    fn a_core_only_update_tells_the_new_core_the_old_line_after_its_handshake() {
        let mut app = ShellApp::new(marspot::app::EventProxy::new());
        let (a, _old_end) = UnixStream::pair().unwrap();
        app.active = Some(conn(a, None));
        app.on_core_version(OLD.into());
        app.retire_for_update("test: core-only update");
        assert!(app.active.is_none(), "the old core was not retired");
        let (ours, theirs) = UnixStream::pair().unwrap();
        theirs.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        let mut next = conn(ours, None);
        next.hello_acked = false;
        app.active = Some(next);
        assert_eq!(app.version_from.as_deref(), Some(OLD), "the line is still held before the handshake");
        app.on_active_hello_ack(marspot::shell_proto::PROTO_VERSION);
        drop(app.active.take());
        let told: Vec<Frame> = frames(theirs).into_iter().filter(|f| f.msg_type == MsgType::VersionFrom).collect();
        assert_eq!(told.len(), 1, "the new core was told {} times", told.len());
        assert_eq!(decode_version_line(&told[0].payload).unwrap(), OLD);
        assert_eq!(app.version_from, None, "the line is kept past the core it was for");
    }

    /// A core that never said its line (one from before the message)
    /// leaves nothing, and the next core is told nothing; a line kept
    /// from an earlier retirement is not lost to it.
    #[test]
    fn a_core_that_said_nothing_hands_nothing_over() {
        let (a, _keep) = UnixStream::pair().unwrap();
        let mut kept = kept_on_retire(Some(&conn(a, None)), None);
        assert_eq!(kept, None);
        let (ours, theirs) = UnixStream::pair().unwrap();
        let next = conn(ours, None);
        tell(&next, &mut kept);
        drop(next);
        assert!(frames(theirs).is_empty(), "a core was told a line nobody handed over");
        let (b, _keep_b) = UnixStream::pair().unwrap();
        assert_eq!(kept_on_retire(Some(&conn(b, None)), Some(OLD.into())).as_deref(), Some(OLD));
        assert_eq!(kept_on_retire(None, None), None);
    }

    /// Across the shell's own exec the line rides in the environment,
    /// is taken out of it before anything can inherit it, and a line
    /// that is not one is dropped.
    #[test]
    fn the_line_crosses_the_shells_exec_and_leaves_the_environment() {
        // SAFETY: nothing else in this test's process reads the environment meanwhile
        unsafe { std::env::set_var(ENV, OLD) };
        take_env();
        assert_eq!(std::env::var_os(ENV), None);
        assert_eq!(handed_over().as_deref(), Some(OLD));
        assert_eq!(handed_over(), None, "taken once");
        // SAFETY: as above
        unsafe { std::env::set_var(ENV, "0.23.0\u{7}") };
        take_env();
        assert_eq!(handed_over(), None);
        take_env();
        assert_eq!(handed_over(), None, "nothing handed over");
    }
}
