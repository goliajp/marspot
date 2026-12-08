//! Panes nest two levels at most: who may become whose child, and the
//! first registry entry of a session started as a child, checked and
//! written under the registry-wide lock a re-parent request takes too.
//!
//! Without the lock a session starting under `P` could find `P` at the
//! top, then `P` be made a child (no live entry names it as parent yet),
//! and then the new entry name `P`: three levels.

use marspot_term::{lx_event, session_registry};

use crate::shadow::ShadowCfg;

/// How many parents up a chain is followed: the registry is written by
/// the sessions, so a broken one can loop.
const WALK_MAX: usize = 16;

/// Why making `sid` a child of `parent` would nest panes three levels
/// deep, if it would.
pub(crate) fn third_level(sid: u64, parent: u64) -> Option<&'static str> {
    if session_registry::read_session_entry(parent).is_ok_and(|e| e.shadow_of != 0) {
        return Some(THIRD_LEVEL_PARENT);
    }
    session_registry::list_session_entries()
        .iter()
        .any(|e| e.shadow_of == sid && e.id != sid && session_registry::entry_is_live(e))
        .then_some(THIRD_LEVEL_CHILDREN)
}

pub(crate) const THIRD_LEVEL_PARENT: &str = "the parent is itself a child pane";
pub(crate) const THIRD_LEVEL_CHILDREN: &str = "a pane with child panes cannot become a child pane";

/// `cfg` with its parent moved up to the top of the parent's chain
/// when the parent is itself a child, said in the log.  The registry
/// entry is not written here: this runs before the session writes it.
pub(crate) fn flattened(sid: u64, cfg: ShadowCfg) -> ShadowCfg {
    let parent_of = |s: u64| session_registry::read_session_entry(s).map_or(0, |e| e.shadow_of);
    let mut top = cfg.parent;
    for _ in 0..WALK_MAX {
        match parent_of(top) {
            0 => break,
            p if p == sid => break,
            p => top = p,
        }
    }
    if top == cfg.parent {
        return cfg;
    }
    lx_event!("L3_SHADOW_FLATTENED", "the parent was itself a child pane; now under the pane at the top",
        session_id = sid, was = cfg.parent, parent = top);
    ShadowCfg { parent: top, ..cfg }
}

/// Write the first registry entry of session `sid` started as `cfg`'s
/// child: `write` gets the parent to name, moved up to the top of its
/// chain.  The look and the write run under the levels lock, so a
/// parent made a child meanwhile either is seen as one here or sees this
/// entry and is refused.  A pane started as nobody's child takes no
/// lock.  Returns what `write` did and the parent it named.
pub(crate) fn register_first<R>(
    sid: u64,
    cfg: ShadowCfg,
    write: impl FnOnce(u64) -> R,
) -> std::io::Result<(R, ShadowCfg)> {
    if cfg.parent == 0 {
        return Ok((write(0), cfg));
    }
    // the lock file is in the registry directory, which a child whose
    // parent never registered may be the first to need
    std::fs::create_dir_all(marspot_term::paths::sessions_dir())?;
    let _held = crate::shadow::lock_levels()?;
    let cfg = flattened(sid, cfg);
    #[cfg(debug_assertions)]
    pause_for_test();
    Ok((write(cfg.parent), cfg))
}

/// `MARSPOT_TEST_FIRST_SHADOW_PAUSE=<path>`: create `path`, then hold the
/// gap between the look and the write open for a while, so a test can
/// send a re-parent request into it.
#[cfg(debug_assertions)]
fn pause_for_test() {
    if let Some(path) = std::env::var_os("MARSPOT_TEST_FIRST_SHADOW_PAUSE") {
        let _ = std::fs::write(path, b"");
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shadow::{Adopt, adopt};
    use std::time::Duration;

    fn top_pane(id: u64) -> session_registry::SessionEntry {
        session_registry::SessionEntry {
            id,
            pid: 0,
            socket: session_registry::session_socket_path(id),
            cols: 80,
            rows: 24,
            title: String::new(),
            cwd: String::new(),
            proto_version: session_registry::PROTO_VERSION,
            created_at_unix: 0,
            shm_name: String::new(),
            shell_child_pid: 0,
            build: String::new(),
            stamps_regions: false,
            shadow_of: 0,
        }
    }

    /// Three top panes; 1 and 2 are each asked to become the other's
    /// child at once, both checks done before either writes if nothing
    /// keeps them apart.  At most one becomes a child.
    #[test]
    fn shadow_session_crossed_parents_make_one_child() {
        let _state = marspot_term::test_env::sandbox_state_dir();
        for id in [1, 2, 3] {
            session_registry::write_session_entry(&top_pane(id)).unwrap();
        }
        let met = (std::sync::Mutex::new(0u32), std::sync::Condvar::new());
        // each waits a while for the other to have checked too
        let rendezvous = || {
            let mut n = met.0.lock().unwrap();
            *n += 1;
            met.1.notify_all();
            drop(met.1.wait_timeout_while(n, Duration::from_millis(200), |n| *n < 2).unwrap());
        };
        let outs: Vec<Result<(), Adopt>> = std::thread::scope(|s| {
            let runs = [(1u64, 2u64), (2, 1)].map(|(sid, parent)| s.spawn(move || adopt(sid, parent, rendezvous)));
            runs.map(|r| r.join().unwrap()).into_iter().collect()
        });
        let refused: Vec<_> = outs
            .iter()
            .filter_map(|o| match o {
                Ok(()) => None,
                Err(Adopt::Refused(why)) => Some(*why),
                Err(Adopt::Lock(e)) => panic!("lock: {e}"),
                Err(Adopt::Entry(e)) => panic!("entry: {e}"),
            })
            .collect();
        assert_eq!(refused, [THIRD_LEVEL_PARENT], "exactly one is refused");
        let parent_of = |id| session_registry::read_session_entry(id).unwrap().shadow_of;
        assert!(parent_of(1) == 0 || parent_of(2) == 0, "1 and 2 are each other's parent");
        assert_eq!(parent_of(3), 0);
    }
}
