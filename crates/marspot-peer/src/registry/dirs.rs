//! Where Claude Code's session registries are, or would appear.

use std::path::{Path, PathBuf};

use marspot_term::agent::AgentKind;

/// The registry directories this user has: `sessions/` under
/// `$CLAUDE_CONFIG_DIR`, `~/.claude` and every `~/.claude-profile-N`,
/// resolved through symlinks so a shared directory appears once.
/// Only directories that exist; none are created.
pub fn default_dirs() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for dir in config_dirs().into_iter().filter_map(|c| c.join("sessions").canonicalize().ok()) {
        if dir.is_dir() && !out.contains(&dir) {
            out.push(dir);
        }
    }
    out
}

/// The `sessions/` of each config directory that exists without one
/// yet: where a registry directory would appear.
pub fn missing_dirs() -> Vec<PathBuf> {
    missing_in(config_dirs())
}

pub(super) fn missing_in(configs: Vec<PathBuf>) -> Vec<PathBuf> {
    configs.into_iter().filter(|c| c.is_dir()).map(|c| c.join("sessions")).filter(|d| d.symlink_metadata().is_err()).collect()
}

fn config_dirs() -> Vec<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    config_dirs_of(&home, std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from))
}

/// `$CLAUDE_CONFIG_DIR` (`config`), then those `home` holds.
pub(super) fn config_dirs_of(home: &Path, config: Option<PathBuf>) -> Vec<PathBuf> {
    let mut cands: Vec<PathBuf> = config.into_iter().collect();
    cands.push(home.join(AgentKind::Claude.home_name()));
    cands.extend(AgentKind::Claude.profile_dirs(home).into_iter().map(|(_, d)| d));
    cands
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No record is written, and no registry waited for, under what only
    /// begins like an account's directory.
    #[test]
    fn registry_dirs_are_those_of_account_directories() {
        let home = marspot_term::test_env::TempDir::new("registry-dirs");
        for name in [".claude-profile-10", ".claude-profile-3", ".claude-profile-3.lock", ".claude-profile-", ".claude-profile-3x"] {
            std::fs::create_dir(home.join(name)).unwrap();
        }
        let named = [".claude", ".claude-profile-3", ".claude-profile-10"].map(|n| home.join(n));
        assert_eq!(config_dirs_of(home.path(), None), named);
        assert_eq!(missing_in(config_dirs_of(home.path(), None)), [named[1].join("sessions"), named[2].join("sessions")]);
    }
}
