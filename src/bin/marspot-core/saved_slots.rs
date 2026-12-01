//! What the saved layout says of sessions, settled before the boot
//! assembly reads it.

use super::*;

/// Empty, in the saved layout, the slots of the sessions whose close was
/// not finished, and write the layout back, before the boot sweep
/// finishes those closes: the sweep removes what marks them closed, and
/// a window restored from a layout still naming them, by this core or
/// one after it, would start their slots afresh.  Returns how the boot
/// sweep may go: when the layout could not be written back, the closes
/// are left for a later core to finish.
pub(super) fn forget_closed_slots(saved: &mut Option<marspot::state::SavedState>) -> Sweep {
    let closed: std::collections::HashSet<u64> = session_registry::closed_session_ids().into_iter().collect();
    let Some(state) = saved.as_mut() else { return Sweep::Full };
    let mut emptied = false;
    for w in &mut state.windows {
        emptied |= empty_closed_slots(w, &closed);
    }
    if emptied && let Err(e) = marspot::state::write(state) {
        lx_warn!("core.state_file.write_failed", &format!("{e}; closed slots not persisted, closes left unfinished"));
        return Sweep::KeepingCloses;
    }
    Sweep::Full
}

/// A slot whose session was closed keeps its place and nothing else; a
/// window left with only such slots keeps one that starts a shell.
pub(super) fn empty_closed_slots(
    w: &mut marspot::state::SavedWindowLayout,
    closed: &std::collections::HashSet<u64>,
) -> bool {
    use marspot::state::PANE_FLAG_DORMANT;
    let mut first = None;
    for (i, p) in w.panes.iter_mut().enumerate() {
        if p.sid != 0 && closed.contains(&p.sid) {
            *p = marspot::state::SavedPane { flags: PANE_FLAG_DORMANT, ..Default::default() };
            first.get_or_insert(i);
        }
    }
    if let Some(i) = first
        && w.panes.iter().all(|p| p.flags & PANE_FLAG_DORMANT != 0)
    {
        w.panes[i].flags &= !PANE_FLAG_DORMANT;
    }
    first.is_some()
}

/// Every sid the saved windows other than the boot one own: those
/// sessions are neither orphans to adopt nor junk to retire, they wait
/// for their own window to be opened.
pub(super) fn reserved_sids(
    saved_windows: &std::collections::VecDeque<(usize, marspot::state::SavedWindowLayout)>,
) -> std::collections::HashSet<u64> {
    let panes = saved_windows.iter().flat_map(|(_, w)| w.panes.iter());
    panes.map(|p| p.sid).filter(|sid| *sid != 0).collect()
}

pub(super) struct SlotSpec {
    pub(super) sid: u64,
    pub(super) cwd: String,
    /// Restore as a dormant placeholder: no reattach,
    /// no resurrect, no spawn.  A placeholder is layout.
    pub(super) dormant: bool,
}

/// Slot specs come from the saved layout; without one, adopt whatever
/// the registry holds (numeric order), padded with anonymous slots up
/// to the grid size.
pub(super) fn slot_specs<'a>(
    saved_state: Option<&marspot::state::SavedWindowLayout>,
    n_sessions: usize,
    registered: impl Iterator<Item = &'a u64>,
    closed: &std::collections::HashSet<u64>,
) -> Vec<SlotSpec> {
    let mut specs: Vec<SlotSpec> = match saved_state {
        Some(s) => s
            .panes
            .iter()
            .take(n_sessions)
            .map(|p| SlotSpec {
                sid: p.sid,
                cwd: p.last_cwd.clone(),
                dormant: p.flags & marspot::state::PANE_FLAG_DORMANT != 0,
            })
            .collect(),
        None => {
            let mut ids: Vec<u64> = registered.copied().collect();
            marspot_sort::all(&mut ids);
            ids.resize(n_sessions, 0);
            let fresh = |sid| SlotSpec { sid, cwd: String::new(), dormant: false };
            ids.into_iter().map(fresh).collect()
        }
    };
    // a slot whose session was closed keeps its place and nothing else
    let mut emptied = None;
    for (i, spec) in specs.iter_mut().enumerate() {
        if closed.contains(&spec.sid) {
            *spec = SlotSpec { sid: 0, cwd: String::new(), dormant: true };
            emptied.get_or_insert(i);
        }
    }
    if let Some(i) = emptied
        && specs.iter().all(|s| s.dormant)
    {
        specs[i].dormant = false;
    }
    specs
}

/// What an assembly does with the registry beyond its own slots.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Sweep {
    /// a restored window's: its own slots only
    Off,
    /// the boot window's: adopt orphans, retire unclaimed dirs, finish closes
    Full,
    /// the boot window's when the saved layout could not be told of the
    /// closes: finishing them would drop what marks their slots closed
    KeepingCloses,
}
