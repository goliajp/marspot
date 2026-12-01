//! Which marspot serves a pane, and where its message process keeps
//! its record: what a hook or a sender needs to reach that process.

use std::fs;
use std::path::{Path, PathBuf};

use crate::panes::{PREFIX, Pane, Table};
use crate::registry;

/// The pane session `pid` sits in, with an address, and the marspot
/// whose table lists it: what a hook needs to report to that marspot.
pub fn served(pid: i32) -> Option<(Pane, String)> {
    served_where(|p| p.pid == pid && p.address.is_some())
}

/// The pane whose address is `address`, and the marspot whose table
/// lists it: whose message process takes what is sent there.
pub fn at_address(address: &str) -> Option<(Pane, String)> {
    served_where(|p| p.address.as_deref() == Some(address))
}

fn served_where(want: impl Fn(&Pane) -> bool) -> Option<(Pane, String)> {
    for dir in registry::default_dirs() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for f in rd.flatten() {
            let name = f.file_name();
            let Some(name) = name.to_str().filter(|n| n.starts_with(PREFIX) && n.ends_with(".json")) else { continue };
            let Some(t) = fs::read_to_string(dir.join(name)).ok().and_then(|s| Table::parse(&s)).filter(Table::writer_alive) else { continue };
            if let Some(p) = t.panes.into_iter().find(|p| want(p)) {
                return Some((p, t.owner));
            }
        }
    }
    None
}

/// The message process of the marspot `owner`: its record's directory.
pub fn mail_dir(owner: &str) -> PathBuf {
    match std::env::var_os("MARSPOT_TEST_MAIL_DIR") {
        Some(d) => PathBuf::from(d),
        None => Path::new(owner).join("peerbus").join("mail"),
    }
}
