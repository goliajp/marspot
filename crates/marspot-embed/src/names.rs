//! The host's sessions by name on the peerbus: `<host>.<session>` and
//! `<host>.h<n>` for its helpers, each leading to its agent's own
//! inbox.  Written as the app writes its pane names, one table per
//! writer in every session registry, under the host's state root as the
//! writer; readers drop it once the host process is gone, and the host
//! writes it again whenever an agent's inbox appears or goes.

use marspot_peer::panes::{self, Pane, Table as Names};

use crate::inner::{Inner, Table};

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
            Some(Pane {
                name: format!("{}.{}", inner.host.as_str(), l.meta.name.as_str()),
                pid: rec.pid,
                socket: rec.socket?,
                code: None,
                base: None,
                agent: Some("claude".into()),
                shadow: false,
            })
        })
        .collect()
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
