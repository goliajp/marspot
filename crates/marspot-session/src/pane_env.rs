//! What a pane's shell is handed on top of the environment it
//! inherits.
//!
//! Applied after the `MARSPOT_` sweep, so what is minted here for this
//! pane survives while every inherited name of that kind still dies.

use std::path::Path;

/// The variables set in pane `id`'s shell.
///
/// The submit-receipt token: L1 derives the same one from the same
/// secret, so neither layer has to send it to the other.  A pane with
/// no token has no receipts, and the submit path reads the screen
/// instead.
///
/// `PATH` with `binaries/current` of the state root, `~/.local/bin` and
/// `~/.kimi-code/bin` on it: the first holds the release's marspot-peer,
/// the others are where the agent CLIs are installed, and an app
/// started by launchd has none of them.
pub(crate) fn for_pane(id: u64) -> Vec<(String, String)> {
    let mut set = Vec::new();
    if let Some(t) = marspot_term::submit_receipt::token_for(id) {
        set.push((marspot_term::submit_receipt::TOKEN_VAR.to_string(), t));
    }
    if let Some(home) = std::env::var_os("HOME") {
        let current = marspot_term::paths::binaries_root().join("current");
        set.push(("PATH".to_string(), path(std::env::var("PATH").ok().as_deref(), Path::new(&home), &current)));
    }
    set
}

fn path(inherited: Option<&str>, home: &Path, current: &Path) -> String {
    marspot_term::paths::path_for_pane(inherited.unwrap_or(marspot_term::paths::DEFAULT_PATH), home, current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pane_path_gains_the_agent_directories_once_and_in_front() {
        let home = Path::new("/Users/x");
        let current = Path::new("/s/binaries/current");
        assert_eq!(
            path(Some("/usr/bin:/bin"), home, current),
            "/s/binaries/current:/Users/x/.local/bin:/Users/x/.kimi-code/bin:/usr/bin:/bin"
        );
        assert_eq!(
            path(Some("/usr/bin:/Users/x/.local/bin:/bin"), home, current),
            "/s/binaries/current:/Users/x/.kimi-code/bin:/usr/bin:/Users/x/.local/bin:/bin"
        );
        assert_eq!(
            path(None, home, current),
            "/s/binaries/current:/Users/x/.local/bin:/Users/x/.kimi-code/bin:/usr/bin:/bin:/usr/sbin:/sbin"
        );
    }
}
