//! Moving staged binaries into `binaries/current/`, and finding what an
//! update could not bring.
//!
//! An updater stages the binaries it knows by name.  One that a release
//! adds is therefore missing after an update from any earlier release,
//! and the new image, which is the latest release already, would not
//! look at that release again.  So it fetches what is missing from it.

use std::path::Path;

use super::unpack::strip_quarantine_xattrs;
use super::{STAGED_BINARIES, cache_dir};

/// Binaries whose copy beside this program or in the app bundle does
/// not count as present.  The bundle keeps the marspot-peer of the disk
/// image it came from, however many updates later, and the agents run
/// whichever copy the shell finds; only one in the tree is of the
/// running release.
const TREE_ONLY: &[&str] = &["marspot-peer"];

/// The binaries an update into `root` left out: the tree runs its own
/// shell, and the binary is neither there, staged, beside this program
/// nor in the app bundle (the last two not for `TREE_ONLY`).
pub(super) fn left_out(root: &Path) -> Vec<&'static str> {
    let tree = root.join("binaries");
    if !tree.join("current/marspot-shell").exists() {
        return Vec::new();
    }
    let beside = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    let bundle = std::env::var_os("MARSPOT_BUNDLE_DIR").map(Into::into);
    let in_tree = [tree.join("current"), tree.join("pending")];
    let outside: Vec<_> = [beside, bundle].into_iter().flatten().collect();
    let present = |b: &str| {
        in_tree.iter().any(|d| d.join(b).exists())
            || (!TREE_ONLY.contains(&b) && outside.iter().any(|d| d.join(b).exists()))
    };
    STAGED_BINARIES.iter().copied().filter(|b| !present(b)).collect()
}

/// Move the unpacked `part` to `dst` where there is nothing: a link,
/// which fails on a file somebody put there meanwhile, and that file
/// stays.  `part` is gone either way.
pub(super) fn place_new(part: &Path, dst: &Path) -> Result<bool, String> {
    let placed = std::fs::hard_link(part, dst);
    let _ = std::fs::remove_file(part);
    match placed {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(format!("place {}: {e}", dst.display())),
    }
}

/// Consume a staged `pending/marspot-session` by promoting it into
/// `current/`.  marspot-core (the only spawner of session engines)
/// calls this at boot and on a session-only live swap (SIGUSR2), so the
/// session binary tracks core in lockstep without the supervisor having
/// to know about it.  No probation: the per-pane swap is self-guarding
/// (`L3Conn::try_promote` adopts the replacement only once it has
/// replayed and published a frame, so a session binary that can't boot
/// leaves the old child serving), and the binary was signature-verified
/// before it ever reached `pending/`.  Returns `Ok(true)` when a
/// promotion happened, `Ok(false)` when nothing was staged.
pub fn promote_pending_session() -> std::io::Result<bool> {
    promote_pending_in(&cache_dir(), "marspot-session")
}

/// The same for `pending/marspot-mail`, which the shell takes before it
/// starts a message process.
pub fn promote_pending_mail() -> std::io::Result<bool> {
    promote_pending_in(&cache_dir(), "marspot-mail")
}

/// The same for `pending/marspot-remote`, which the shell takes as it
/// starts.
pub fn promote_pending_remote() -> std::io::Result<bool> {
    promote_pending_in(&cache_dir(), "marspot-remote")
}

/// The same for `pending/marspot-peer`, which the shell takes as it
/// starts, before it writes the agents' hook and MCP settings.
pub fn promote_pending_peer() -> std::io::Result<bool> {
    promote_pending_in(&cache_dir(), "marspot-peer")
}

pub(super) fn promote_pending_in(root: &Path, bin: &str) -> std::io::Result<bool> {
    let pending = root.join("binaries/pending").join(bin);
    let current = root.join("binaries/current").join(bin);
    if !pending.exists() || crate::stage_age::admit(&pending, &current, bin).is_err() {
        return Ok(false);
    }
    if let Some(parent) = current.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(&pending, &current)?;
    strip_quarantine_xattrs(&current);
    Ok(true)
}
