//! What the keeper must still know after the shell is replaced, and
//! what it tells the core.
//!
//! `plugins/kept/touched.tsv`: per kept pane, the shell someone typed
//! into, as `sid<TAB>pid<TAB>start_us`.  The control hub's record of
//! input lives in the shell's memory and is gone after an update; a
//! kept pane whose person quit the agent must not get it started again
//! by the next shell.  A shell that is not the pane's any more says
//! nothing, so a row is only ever replaced or dropped with its pane.
//!
//! The marks: kept panes whose agent does not run and that the keeper
//! leaves alone, drawn in the sidebar (`PaneKept`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use marspot::pidtree::ProcId;

use crate::pane_decls::PaneDecls;

#[derive(Default)]
pub(crate) struct Touched {
    path: Option<PathBuf>,
    shells: HashMap<u64, ProcId>,
}

impl Touched {
    /// The rows in `dir`, as the last shell left them.
    pub(crate) fn load(dir: PathBuf) -> Self {
        let path = dir.join("touched.tsv");
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let mut shells = HashMap::new();
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            let [sid, pid, start] = f[..] else { continue };
            let (Ok(sid), Ok(pid), Ok(start_us)) = (sid.parse(), pid.parse(), start.parse()) else { continue };
            if shells.len() < marspot_term::kept_panes::CAP {
                shells.insert(sid, ProcId { pid, start_us });
            }
        }
        Self { path: Some(path), shells }
    }

    /// Whether `shell` of pane `sid` was typed into, as far as any shell
    /// process saw.
    pub(crate) fn has(&self, sid: u64, shell: ProcId) -> bool {
        self.shells.get(&sid) == Some(&shell)
    }

    /// Pane `sid`'s `shell` was typed into; only the kept panes `kept`
    /// keep a row.  The file's new text when it changed, for the
    /// keeper's thread to write ([`write_touched`]).
    pub(crate) fn note(&mut self, sid: u64, shell: ProcId, kept: impl Fn(u64) -> bool) -> Option<String> {
        let before = self.shells.len();
        self.shells.retain(|s, _| kept(*s));
        let new = self.shells.insert(sid, shell) != Some(shell);
        if !new && before == self.shells.len() {
            return None;
        }
        Some(self.shells.iter().map(|(s, p)| format!("{s}\t{}\t{}\n", p.pid, p.start_us)).collect())
    }

    /// Where the rows are kept; None for a keeper with no state directory.
    pub(crate) fn path(&self) -> Option<&PathBuf> {
        self.path.as_ref()
    }
}

/// Replace the file at `path` with `text`.
pub(crate) fn write_touched(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// The panes marked now, and the ones the shell was last told of.
static MARKS: Mutex<(Vec<u64>, Vec<u64>)> = Mutex::new((Vec::new(), Vec::new()));

/// The keeper's marks after a pass: exactly `sids`.
pub(crate) fn set_marks(sids: Vec<u64>) {
    MARKS.lock().unwrap().0 = sids;
}

/// The panes marked now.
#[cfg(test)]
pub(crate) fn marks() -> Vec<u64> {
    MARKS.lock().unwrap().0.clone()
}

/// Declare every mark that changed since the last call; a pane marked
/// before and not now is declared unmarked.
pub(crate) fn declare(decls: &mut PaneDecls<bool>) {
    let mut m = MARKS.lock().unwrap();
    let (now, told) = &mut *m;
    for sid in told.iter().filter(|s| !now.contains(s)) {
        decls.declare(*sid, false);
    }
    for sid in now.iter() {
        decls.declare(*sid, true);
    }
    *told = now.clone();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_shell_is_known_to_the_next_shell_process() {
        let dir = marspot_term::test_env::TempDir::new("kept-touched");
        let mut t = Touched::load(dir.path().to_path_buf());
        let sh = ProcId { pid: 4242, start_us: 77 };
        let text = t.note(9, sh, |_| true).expect("a new row");
        assert!(t.note(9, sh, |_| true).is_none(), "written once");
        write_touched(t.path().unwrap(), &text).unwrap();
        let again = Touched::load(dir.path().to_path_buf());
        assert!(again.has(9, sh));
        assert!(!again.has(9, ProcId { pid: 4242, start_us: 78 }), "another shell was not typed into");
        let mut t = again;
        let text = t.note(10, sh, |s| s == 10).unwrap();
        write_touched(t.path().unwrap(), &text).unwrap();
        assert!(!Touched::load(dir.path().to_path_buf()).has(9, sh), "a pane no longer kept loses its row");
    }
}
