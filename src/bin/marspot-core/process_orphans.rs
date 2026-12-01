//! The processes closed panes left running, for the process monitor:
//! the shell's zombie watch records them (`marspot::zombie::orphans`),
//! the monitor lists the ones still running as the last entry of its
//! panes, for a person to end.  Nothing here ends them on its own.
//! And what marspot runs beside the panes, named by their pid files.

use marspot_proc::{ProcNode, ProcRow};
use marspot::zombie::orphans;

/// The trees of what closed panes left, from the record on disk; None
/// when nothing they left runs.  A local file read, like the panes'
/// entry files, once a refresh.
pub(super) fn left(all: &[ProcRow]) -> Option<Vec<(String, ProcNode)>> {
    let body = std::fs::read_to_string(orphans::path(&marspot::paths::state_root())).ok()?;
    left_in(&body, all)
}

/// [`left`] from the record's text `body`: every line whose process
/// still runs as the one recorded, with its descendants, labelled
/// with the pane's name before it closed and the command.  The oldest
/// first, as the record has them.
pub(super) fn left_in(body: &str, all: &[ProcRow]) -> Option<Vec<(String, ProcNode)>> {
    let mut out = Vec::new();
    for o in orphans::parse(body) {
        let Some(row) = all.iter().find(|r| r.pid == o.id.pid) else { continue };
        if row.start_us != o.id.start_us || out.iter().any(|(_, t): &(String, ProcNode)| t.pid == o.id.pid) {
            continue;
        }
        let Some(tree) = marspot_proc::tree_rooted_at(row.pid, all) else { continue };
        let pane = if o.name.is_empty() { format!("sid {}", o.sid) } else { o.name };
        out.push((format!("{pane} · {}", row.comm), tree));
    }
    (!out.is_empty()).then_some(out)
}

/// The message process (`marspot-peer mail`), from the pid file it
/// writes: `<pid> <start in µs>`.  None when it is not running.
pub(super) fn services(all: &[ProcRow]) -> Option<Vec<(String, ProcNode)>> {
    let body = std::fs::read_to_string(marspot::paths::state_root().join("peerbus").join("mail").join("mail.pid")).ok()?;
    services_in(&body, all)
}

/// When the message process is not running and the shell waits to
/// start it again: the text for the monitor, from `mail.restart`
/// (`<failures> <next try, unix seconds>`).
pub(super) fn services_down(now_unix: u64) -> Option<String> {
    let body = std::fs::read_to_string(marspot::paths::state_root().join("peerbus").join("mail").join("mail.restart")).ok()?;
    services_down_in(&body, now_unix)
}

pub(super) fn services_down_in(body: &str, now_unix: u64) -> Option<String> {
    let mut words = body.split_whitespace();
    let failures: u32 = words.next()?.parse().ok()?;
    let at: u64 = words.next()?.parse().ok()?;
    Some(marspot::ui::strings::text(marspot::ui::strings::Arg::MailRestart { failures, in_secs: at.saturating_sub(now_unix) }))
}

/// [`services`] from the pid file's text `body`.
pub(super) fn services_in(body: &str, all: &[ProcRow]) -> Option<Vec<(String, ProcNode)>> {
    let mut words = body.split_whitespace();
    let pid: i32 = words.next()?.parse().ok()?;
    let start: u64 = words.next()?.parse().ok()?;
    let row = all.iter().find(|r| r.pid == pid && r.start_us == start)?;
    let tree = marspot_proc::tree_rooted_at(row.pid, all)?;
    Some(vec![("marspot-peer mail".to_string(), tree)])
}
