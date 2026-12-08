//! Single source of truth for marspot's on-disk state locations.
//!
//! `MARSPOT_STATE_DIR` overrides the root.  That one knob is what
//! separates the *installed* app (default root, the terminal the
//! user lives in) from every dev / test world: `bin/test-*.sh` and
//! `bin/run.sh` export their own state dir, run their own shelld on
//! their own socket, and can kill processes / wipe state freely
//! without ever touching the production instance.
//!
//! Everything that names a path under the state root MUST come
//! through here — a hardcoded `~/Library/Caches/marspot` anywhere
//! else is a sandbox escape.

use std::path::PathBuf;

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

/// State root: `$MARSPOT_STATE_DIR`, else
/// `~/Library/Application Support/marspot` (the installed app's
/// world).
///
/// RFC-004 D.1 — moved OUT of `~/Library/Caches/marspot`: macOS
/// treats Caches as purgeable under disk pressure (and cleaner
/// tools wipe it wholesale), which is no home for the user's
/// terminal history.  `migrate_legacy_state_root()` renames the old
/// root here once and leaves a symlink behind, so live processes
/// (open fds survive the rename) and not-yet-recompiled binaries
/// (paths resolve through the symlink) never notice.
pub fn state_root() -> PathBuf {
    if let Some(dir) = std::env::var_os("MARSPOT_STATE_DIR") {
        return PathBuf::from(dir);
    }
    default_state_root()
}

/// The state root of a process that has no `MARSPOT_STATE_DIR`.
pub fn default_state_root() -> PathBuf {
    home().join("Library/Application Support/marspot")
}

/// RFC-004 D.1 — one-time migration `~/Library/Caches/marspot` →
/// `~/Library/Application Support/marspot`.  Call at every binary's
/// earliest entry (before logx / any path use).  Idempotent + cheap
/// (two lstats on the steady state).  Rules:
///
///   - `MARSPOT_STATE_DIR` set (dev/test sandbox) → no-op
///   - new root already a real dir → done (steady state)
///   - old root a real dir (not the symlink we leave behind) →
///     `rename(old, new)` + `symlink(new, old)`.  rename is atomic
///     on the same volume; open fds keep working; stragglers that
///     still compute the old path resolve through the symlink.
///   - neither exists → nothing to migrate (fresh install; dirs are
///     created lazily by whoever needs them)
///
/// The symlink step failing is non-fatal (data already safe at the
/// new root); worst case an OLD binary recreates a plain dir at the
/// old path and its writes land in a parallel world until the next
/// image swap — the same exposure every migration scheme has for
/// un-upgraded writers, accepted.
pub fn migrate_legacy_state_root() {
    if std::env::var_os("MARSPOT_STATE_DIR").is_some() {
        return;
    }
    let new_root = state_root();
    let old_root = home().join("Library/Caches/marspot");
    // symlink_metadata: never follow — the post-migration old path
    // IS a symlink and must read as "already migrated".
    let old_is_real_dir = std::fs::symlink_metadata(&old_root)
        .map(|m| m.is_dir())
        .unwrap_or(false);
    let new_exists = std::fs::symlink_metadata(&new_root).is_ok();
    if !old_is_real_dir || new_exists {
        return;
    }
    // 2026-07-17 现场教训 — process barrier.  Renaming the root
    // while OTHER marspot processes are alive is unsafe in the
    // mixed-image window: an old-image L3 that recreates a path
    // under the old root (create_dir_all on entry rewrite) would
    // fork the state tree.  Only the true cold-boot first process
    // migrates: if any other marspot-shell/-core/-session is
    // running, skip — a later boot gets it.  (Racing NEW processes
    // are also serialized by this: whoever sees a sibling defers.)
    if other_marspot_processes_alive() {
        return;
    }
    migrate_roots(&old_root, &new_root);
}

/// Barrier-free migration body — separated so tests can exercise the
/// rename+symlink mechanics while a real marspot app is running on
/// the machine (the barrier would otherwise always defer under test).
fn migrate_roots(old_root: &std::path::Path, new_root: &std::path::Path) {
    if let Some(parent) = new_root.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match std::fs::rename(old_root, new_root) {
        Ok(()) => {
            let _ = std::os::unix::fs::symlink(new_root, old_root);
        }
        Err(e) => {
            // Keep running on the old root via the unchanged
            // computed paths?  No — state_root() already answers the
            // NEW path.  A failed rename with no new dir leaves
            // lazy create_dir_all to start fresh at the new root,
            // which silently forks the user's state.  Fall back HARD:
            // symlink new → old so both names alias the surviving
            // data until a later boot can migrate for real.
            let _ = std::os::unix::fs::symlink(old_root, new_root);
            eprintln!(
                "[marspot] state-root migration failed ({e}); \
                 aliased {} → {}",
                new_root.display(),
                old_root.display()
            );
        }
    }
}

/// Log directory.  The installed app logs to the conventional
/// `~/Library/Logs/Marspot`; sandboxed runs keep logs inside their
/// state root so one `rm -rf` cleans everything.
pub fn log_dir() -> PathBuf {
    if std::env::var_os("MARSPOT_STATE_DIR").is_some() {
        return state_root().join("logs");
    }
    home().join("Library/Logs/Marspot")
}

pub fn supervisor_log() -> PathBuf {
    log_dir().join("supervisor.log")
}

/// Per-session storage root (RFC-003: each L3 owns one subdirectory
/// with its bytelog + entry.toml + sock).
pub fn sessions_dir() -> PathBuf {
    state_root().join("sessions")
}

/// Supervisor binary slots (current/prev/pending/quarantine).
pub fn binaries_root() -> PathBuf {
    state_root().join("binaries")
}

/// Shell crash-loop launch journal.
pub fn shell_launch_journal() -> PathBuf {
    state_root().join("shell_launches.tsv")
}

/// Running GUI shell's pid file — lets `--trigger` / `--status` /
/// scripts target the shell of *this* state root instead of
/// whichever marspot-shell process `ps` happens to list first.
pub fn shell_pid_file() -> PathBuf {
    state_root().join("shell.pid")
}

/// PATH for a process that has none: the one launchd gives an app.
pub const DEFAULT_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// `path` with `<home>/.local/bin` in front, unless it is already an
/// element.
///
/// The agent CLIs' installers put their commands there, and a stock
/// macOS shell does not search it.  Putting it on the PATH a pane
/// starts with makes the commands found without editing a shell
/// profile, which is the user's file.
pub fn path_with_local_bin(path: &str, home: &std::path::Path) -> String {
    let local = home.join(".local/bin");
    match local.to_str() {
        Some(l) if !path.split(':').any(|p| p == l) => format!("{l}:{path}"),
        _ => path.to_string(),
    }
}

/// `path` with the directories the agent CLIs are installed into in
/// front: `<home>/.local/bin`, and `<home>/.kimi-code/bin`, where
/// kimi's own installer puts it and from where it updates itself.
pub fn path_with_agent_bins(path: &str, home: &std::path::Path) -> String {
    let kimi = home.join(".kimi-code/bin");
    let with_kimi = match kimi.to_str() {
        Some(k) if !path.split(':').any(|p| p == k) => format!("{k}:{path}"),
        _ => path.to_string(),
    };
    path_with_local_bin(&with_kimi, home)
}

/// [`path_with_agent_bins`] with `<state root>/binaries/current` in
/// front of all, taken out of wherever else it stood: the PATH a pane
/// starts with.
///
/// That directory holds the marspot-peer of the running release, which
/// an update and an install keep current; `~/.local/bin` can hold an
/// older one an earlier install left, and the agents in the pane must
/// find the current one first.
pub fn path_for_pane(path: &str, home: &std::path::Path, binaries_current: &std::path::Path) -> String {
    let with_agents = path_with_agent_bins(path, home);
    let Some(c) = binaries_current.to_str() else { return with_agents };
    let rest: Vec<&str> = with_agents.split(':').filter(|p| *p != c).collect();
    format!("{c}:{}", rest.join(":"))
}

/// Any marspot process other than this one alive?  Asks the platform
/// for the pid table and each pid's executable — no fork, no shell.
/// Conservative: a question the platform cannot answer reads as
/// "somebody might be alive", so the migration defers rather than
/// racing.
fn other_marspot_processes_alive() -> bool {
    let me = std::process::id() as i32;
    let Some(pids) = crate::platform::all_pids() else {
        return true;
    };
    for pid in pids {
        if pid <= 0 || pid == me {
            continue;
        }
        let Some(name) = crate::platform::pid_exe_name(pid) else {
            continue;
        };
        if name.starts_with("marspot-shell")
            || name.starts_with("marspot-core")
            || name.starts_with("marspot-session")
            || name == "marspot"
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every test process has `MARSPOT_STATE_DIR` set (cargo's config
    /// sets it), so the default is only reachable with it removed.
    #[test]
    fn default_root_is_under_application_support() {
        let home = crate::test_env::TempDir::new("default-root-home");
        let mut env = crate::test_env::EnvGuard::new();
        env.remove("MARSPOT_STATE_DIR").set("HOME", home.path());
        assert_eq!(
            state_root(),
            home.join("Library/Application Support/marspot")
        );
        assert_eq!(log_dir(), home.join("Library/Logs/Marspot"));
    }

    /// RFC-004 D.1 — migration renames the legacy Caches root to the
    /// new location and leaves a symlink; idempotent on re-run.
    #[test]
    fn migrate_legacy_root_renames_and_symlinks() {
        let home = crate::test_env::TempDir::new("d1-home");
        let fake_home = home.path();
        let old = fake_home.join("Library/Caches/marspot");
        std::fs::create_dir_all(old.join("sessions/7")).unwrap();
        std::fs::write(old.join("sessions/7/bytelog"), b"H").unwrap();
        let mut env = crate::test_env::EnvGuard::new();
        env.remove("MARSPOT_STATE_DIR").set("HOME", fake_home);
        let new = fake_home.join("Library/Application Support/marspot");
        migrate_roots(&old, &new);
        assert!(
            std::fs::symlink_metadata(&new).unwrap().is_dir(),
            "new root must be a real dir"
        );
        assert_eq!(
            std::fs::read(new.join("sessions/7/bytelog")).unwrap(),
            b"H",
            "content must travel"
        );
        assert!(
            std::fs::symlink_metadata(&old)
                .unwrap()
                .file_type()
                .is_symlink(),
            "old path must be a symlink"
        );
        // Old path still resolves to the same content (straggler
        // binaries keep working through the alias).
        assert_eq!(std::fs::read(old.join("sessions/7/bytelog")).unwrap(), b"H");
        // Idempotent at the public entry (barrier + exists-check):
        migrate_legacy_state_root();
        assert!(std::fs::symlink_metadata(&new).unwrap().is_dir());
    }

    #[test]
    fn local_bin_goes_in_front_unless_it_is_already_an_element() {
        let home = std::path::Path::new("/Users/x");
        assert_eq!(path_with_local_bin(DEFAULT_PATH, home), format!("/Users/x/.local/bin:{DEFAULT_PATH}"));
        let has = "/usr/bin:/Users/x/.local/bin";
        assert_eq!(path_with_local_bin(has, home), has);
        // another directory that merely starts the same is not it
        assert_eq!(
            path_with_agent_bins(DEFAULT_PATH, home),
            format!("/Users/x/.local/bin:/Users/x/.kimi-code/bin:{DEFAULT_PATH}")
        );
        let both = "/Users/x/.kimi-code/bin:/usr/bin:/Users/x/.local/bin";
        assert_eq!(path_with_agent_bins(both, home), both);
        let near = "/Users/x/.local/bin2:/usr/bin";
        assert_eq!(path_with_local_bin(near, home), format!("/Users/x/.local/bin:{near}"));
    }

    #[test]
    fn the_binaries_tree_goes_before_local_bin_in_a_panes_path() {
        let home = std::path::Path::new("/Users/x");
        let current = std::path::Path::new("/s/binaries/current");
        assert_eq!(
            path_for_pane(DEFAULT_PATH, home, current),
            format!("/s/binaries/current:/Users/x/.local/bin:/Users/x/.kimi-code/bin:{DEFAULT_PATH}")
        );
        let has = "/s/binaries/current:/Users/x/.local/bin:/Users/x/.kimi-code/bin:/usr/bin";
        assert_eq!(path_for_pane(has, home, current), has, "once");
        let behind = "/Users/x/.local/bin:/Users/x/.kimi-code/bin:/s/binaries/current:/usr/bin";
        assert_eq!(path_for_pane(behind, home, current), has, "moved to the front");
    }

    #[test]
    fn children_live_under_root() {
        let root = state_root();
        for p in [
            sessions_dir(),
            binaries_root(),
            shell_launch_journal(),
            shell_pid_file(),
        ] {
            assert!(p.starts_with(&root), "{p:?} escapes {root:?}");
        }
    }
}
