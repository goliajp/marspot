//! The worker's side of the message process: the inboxes an earlier
//! image of this shell left with it, and the panes it was last told of.
//!
//! An image that starts after an exec finds the inboxes the earlier one
//! had still open, kept by the message process: their records stay,
//! and binding the same session again takes the same inbox back
//! (`inbox_relay`).  One no binding has taken back within
//! [`ADOPT_WITHIN`] is closed and its record removed: its session ended
//! or moved while the shell was being replaced.

use marspot_term::id_hash::IdSet;
use std::time::{Duration, Instant};

use marspot_peer::panes::Pane;
use marspot_peer::registry;
use marspot_term::{lx_info, lx_warn};

use super::mail_client;
use super::mail_proc;
use super::worker::Worker;

pub(super) const ADOPT_WITHIN: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct MailSide {
    /// Relays an earlier image left: (id, relay pid).
    adoptable: Vec<(String, i32)>,
    pub(super) adopt_until: Option<Instant>,
    /// The message process, the open panes, the table and whether the
    /// hooks are silent (`peer_age`), as last told.
    told: Option<(u64, Vec<u16>, Vec<Pane>, bool)>,
}

impl Worker {
    /// The pids of the relays the message process keeps from an
    /// earlier image: their records are not leftovers.
    pub(super) fn relays_kept(&mut self) -> IdSet<i32> {
        self.mail.adoptable = mail_client::relays(&mail_proc::dir());
        if !self.mail.adoptable.is_empty() {
            lx_info!("peerbus.inbox.kept", "inboxes an earlier image left are waiting to be taken back", count = self.mail.adoptable.len());
            self.mail.adopt_until = Some(Instant::now() + ADOPT_WITHIN);
        }
        self.mail.adoptable.iter().map(|(_, pid)| *pid).collect()
    }

    /// Close each kept inbox no binding took back.
    pub(super) fn adopt_due(&mut self) {
        self.mail.adopt_until = None;
        let taken: IdSet<i32> = self.bindings.values().map(|b| b.inbox.relay_pid()).chain(self.gemini.values().map(|g| g.inbox.relay_pid())).collect();
        for (id, pid) in std::mem::take(&mut self.mail.adoptable) {
            if taken.contains(&pid) {
                continue;
            }
            lx_info!("peerbus.inbox.not_taken", "an inbox an earlier image left was not taken back; closing it", id = id.clone(), relay_pid = pid);
            if let Err(e) = mail_client::close_relay(&mail_proc::dir(), &id) {
                lx_warn!("peerbus.inbox.close_failed", &e, id = id);
            }
            for d in registry::default_dirs() {
                let _ = registry::remove_ours(&d, pid);
            }
        }
    }

    /// Tell the message process which panes are open, after the table
    /// it reads them from was written; again whenever either changed,
    /// another marspot-peer was installed or another message process took
    /// over.
    pub(super) fn tell_mail(&mut self, open: Vec<u16>, table: &[Pane]) {
        let now = (mail_client::generation(), open, table.to_vec(), super::peer_age::silent_hooks());
        if self.mail.told.as_ref() == Some(&now) {
            return;
        }
        if mail_client::tell_panes(&mail_proc::dir(), &self.owner, &now.1, now.3) {
            self.mail.told = Some(now);
        }
    }
}
