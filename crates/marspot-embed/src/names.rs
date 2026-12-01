//! The host's sessions by name on the peerbus: `<host>.<session>` and
//! `<host>.h<n>` for its helpers, each leading to its agent's own
//! inbox.  Written as the app writes its pane names, one table per
//! writer in every session registry, under the host's state root as the
//! writer; readers drop it once the host process is gone, and the host
//! writes it again whenever an agent's inbox appears or goes.  A
//! session whose inbound goes through the host is named by the host's
//! socket for it (`divert`), not its agent's.

use marspot_peer::panes::{self, Pane, Table as Names};

use crate::inner::{Inner, Table};
use crate::types::Inbound;

fn owner(inner: &Inner) -> String {
    inner.root.path().to_string_lossy().into_owned()
}

/// The names as they stand now.
fn current(inner: &Inner, t: &Table) -> Vec<Pane> {
    t.sessions
        .values()
        .filter(|l| l.pid != 0)
        .filter_map(|l| {
            let rec = crate::claude::record(&l.meta)?;
            let routed = l.meta.reach.inbound == Inbound::ViaHost;
            let own = rec.socket?;
            Some(Pane {
                name: format!("{}.{}", inner.host.as_str(), l.meta.name.as_str()),
                pid: rec.pid,
                socket: if routed { crate::divert::path(&inner.root, l.meta.id.0).to_string_lossy().into_owned() } else { own },
                code: None,
                base: None,
                agent: Some("claude".into()),
                shadow: false,
                routed,
                sid: None,
                address: None,
            })
        })
        .collect()
}

/// The sessions whose inbound goes through the host, for
/// [`crate::divert::sync`], which binds and removes sockets and so is
/// called with the table unlocked, before [`publish`] names them.
pub(crate) fn routed(t: &Table) -> Vec<u64> {
    t.sessions.values().filter(|l| l.pid != 0 && l.meta.reach.inbound == Inbound::ViaHost).map(|l| l.meta.id.0).collect()
}

/// Write the table when the names changed since it was last written.
pub(crate) fn publish(inner: &Inner, t: &mut Table) {
    let now = current(inner, t);
    if t.names.as_ref() == Some(&now) {
        return;
    }
    let pid = std::process::id() as i32;
    let names = Names { owner: owner(inner), pid, proc_start: marspot_peer::proc::lstart(pid).unwrap_or_default(), panes: now.clone() };
    if panes::write(&names).is_ok() {
        t.names = Some(now);
    }
}

/// The table removed, on close.
pub(crate) fn withdraw(inner: &Inner) {
    panes::remove(&owner(inner));
}
