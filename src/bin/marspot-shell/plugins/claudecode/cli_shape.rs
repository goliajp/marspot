//! What tells a claude pane: where the CLI keeps its config and
//! transcripts, and which process is the CLI.

use std::path::PathBuf;

use crate::plugins::pidtree;

/// `CLAUDE_CONFIG_DIR` as a path, or the CLI's default when unset.
pub(crate) fn config_dir_or_default(config_dir: Option<&str>) -> PathBuf {
    match config_dir {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".claude"),
    }
}

/// Encode a filesystem path into claude's project directory naming
/// convention (`/Users/foo/bar` → `-Users-foo-bar`).
pub(super) fn encode_project_dir(cwd: &std::path::Path) -> String {
    cwd.to_string_lossy().replace('/', "-")
}

/// Heuristic: is this descendant the `claude` CLI?  Walks argv —
/// the comm fast-path was a dead end because recent claude builds
/// mangle the process name to the version string ("2.1.177") via
/// `exec -a`, so a `comm == "claude"` prefilter would miss every
/// real claudecode process.  argv[0] survives the rename (it's the
/// original exec path), so the program argv[0] names
/// (`pidtree::program_name`, which also takes a release under
/// `claude/versions/`) is the reliable signal.
pub(crate) fn looks_like_claudecode(d: &pidtree::ProcRow) -> bool {
    pidtree::proc_cmdline(d.pid).is_some_and(|line| pidtree::program_name(&line) == "claude")
}

/// The claude a pane is running, by the rule in
/// [`Session::agent`](crate::observe::Session::agent): the program in
/// front of the pane, and nothing a program there started.
pub(crate) fn pane_claude(s: &crate::observe::Session) -> Option<&crate::observe::Proc> {
    s.agent(|p| p.name() == "claude")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::observe::Proc;
    use crate::observe::tests::{row, session_with};

    fn proc(argv0: &str) -> Proc {
        let argv: Vec<String> = vec![argv0.into(), "--session-id".into(), "9e304c9a-93d3-428d-a6a6-fc537db59dc7".into()];
        Proc { row: row(10, 1, "2.1.335"), argv: Some(Arc::from(argv)) }
    }

    /// Claude Code started again under its versioned path is the pane's
    /// claude; another program named by a version is not.
    #[test]
    fn a_release_under_the_claude_versions_directory_is_the_pane_s_claude() {
        let pane = session_with(vec![proc("/Users/u/.local/share/claude/versions/2.1.335")], 10);
        assert_eq!(super::pane_claude(&pane).map(|p| p.row.pid), Some(10));
        assert!(pane.find("claude").is_some());
        let pane = session_with(vec![proc("/opt/tool/versions/2.1.335")], 10);
        assert!(super::pane_claude(&pane).is_none());
    }
}
