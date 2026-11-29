//! The strip rows the user cleared with `x`, kept with the panes'
//! parents and written to the state directory (`dismissed-rows`), so a
//! core that starts again or is swapped in hides the same rows.
//!
//! A row is cleared for one run of the pane it describes: the run is
//! the `started_ms` the shell gives the row, 0 while it has given none.
//! It stays cleared until the shell describes that pane with another
//! run, or until its pane is over: it ended here before the shell gave
//! it a run, or it is gone and the shell, having told all, describes it
//! no more.  The cap drops the oldest first.
//!
//! The file starts with a `v1` line; a reader takes the first two
//! fields of each line after it and skips what it does not read, so a
//! later writer can add fields.

/// Rows kept cleared at most.
pub(crate) const DISMISSED_CAP: usize = 64;

const RECORD: &str = "dismissed-rows";
const HEADER: &str = "v1";

fn record_path() -> std::path::PathBuf {
    marspot_term::paths::state_root().join(RECORD)
}

#[derive(Default)]
pub(crate) struct Dismissed {
    /// `(session, run)`, the one cleared longest ago first.
    rows: Vec<(u64, u64)>,
    loaded: bool,
    /// Changed since last written.
    dirty: bool,
}

impl Dismissed {
    /// Read what an earlier core wrote, once: the newest [`DISMISSED_CAP`]
    /// of them.  A line that does not read is skipped.
    pub(crate) fn load_once(&mut self) {
        if std::mem::replace(&mut self.loaded, true) {
            return;
        }
        let Ok(text) = std::fs::read_to_string(record_path()) else { return };
        let read = |l: &str| {
            let mut f = l.split_whitespace();
            Some((f.next()?.parse().ok()?, f.next()?.parse().ok()?))
        };
        let mut rows: Vec<(u64, u64)> = text.lines().filter_map(read).collect();
        rows.drain(..rows.len().saturating_sub(DISMISSED_CAP));
        self.rows = rows;
    }

    /// Whether the row of `sid` in its run `run` is cleared.
    pub(crate) fn holds(&self, sid: u64, run: u64) -> bool {
        self.rows.iter().any(|&(s, r)| s == sid && (r == 0 || run == 0 || r == run))
    }

    /// The user cleared the row of `sid` in its run `run`.
    pub(crate) fn add(&mut self, sid: u64, run: u64) {
        self.rows.retain(|d| d.0 != sid);
        if self.rows.len() >= DISMISSED_CAP {
            self.rows.remove(0);
        }
        self.rows.push((sid, run));
        self.dirty = true;
    }

    /// The pane `sid` ended here: a row it was cleared in before any run
    /// was known is of nothing now, and must not hide a pane given its id
    /// later.
    pub(crate) fn ended(&mut self, sid: u64) {
        let before = self.rows.len();
        self.rows.retain(|d| d.0 != sid || d.1 != 0);
        self.dirty |= self.rows.len() != before;
    }

    /// The id of a pane that ended here is a new pane's: no row of the
    /// one before is cleared for it.
    pub(crate) fn reused(&mut self, sid: u64) {
        let before = self.rows.len();
        self.rows.retain(|d| d.0 != sid);
        self.dirty |= self.rows.len() != before;
    }

    /// Follow the runs the shell describes now (`run_of`: None when no
    /// record has a row of the pane, else its run, 0: none given): one
    /// cleared before any run was known takes the run, one of another
    /// run is over, and so is one of a pane gone (`live`: it is there)
    /// that the shell, having told all (`told`), describes no
    /// more.  Whether any changed.
    pub(crate) fn follow(&mut self, run_of: impl Fn(u64) -> Option<u64>, live: impl Fn(u64) -> bool, told: bool) -> bool {
        let before = self.rows.len();
        let mut taken = false;
        self.rows.retain_mut(|d| match run_of(d.0) {
            None => !told || live(d.0),
            Some(0) => true,
            Some(r) if d.1 == 0 => {
                d.1 = r;
                taken = true;
                true
            }
            Some(r) => r == d.1,
        });
        let changed = taken || self.rows.len() != before;
        self.dirty |= changed;
        changed
    }

    /// Write the rows if they changed since last written.
    pub(crate) fn write_if_changed(&mut self) {
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        let path = record_path();
        let tmp = path.with_extension("tmp");
        let rows: String = self.rows.iter().map(|(s, r)| format!("{s} {r}\n")).collect();
        let body = format!("{HEADER}\n{rows}");
        if let Err(e) = std::fs::write(&tmp, body).and_then(|()| std::fs::rename(&tmp, &path)) {
            marspot::lx_warn!("core.strip.dismissed_unwritten", &format!("{e}"), n = self.rows.len());
        }
    }
}

#[cfg(test)]
#[test]
fn helper_dismissed_rows_hold_for_their_run_and_outlive_the_core() {
    let _sb = marspot_term::test_env::sandbox_state_dir();
    let mut d = Dismissed::default();
    d.load_once();
    d.add(5, 0);
    d.add(6, 77);
    assert!(d.holds(5, 0) && d.holds(5, 31), "cleared before a run was known: any run until one is");
    assert!(d.holds(6, 77) && d.holds(6, 0) && !d.holds(6, 78));
    d.write_if_changed();
    let mut again = Dismissed::default();
    again.load_once();
    assert_eq!(again.rows, [(5, 0), (6, 77)], "a core that starts again reads them");
    let live = |_| false;
    assert!(again.follow(|s| Some(if s == 5 { 31 } else { 77 }), live, false), "5 takes its run");
    assert!(again.holds(5, 31) && !again.holds(5, 32));
    assert!(again.follow(|s| Some(if s == 6 { 78 } else { 0 }), live, false), "a new run of 6 brings its row back");
    assert!(!again.holds(6, 78) && again.holds(5, 31));
    assert!(!again.follow(|_| None, live, false), "nothing said yet: nothing changes");
    assert!(!again.follow(|_| None, |s| s == 5, true), "a pane still there keeps its row cleared");
    for sid in 100..100 + DISMISSED_CAP as u64 {
        again.add(sid, 1);
    }
    assert_eq!(again.rows.len(), DISMISSED_CAP, "capped");
    assert!(!again.holds(5, 31), "the oldest went first");
    assert!(again.follow(|s| (s != 100).then_some(1), live, true), "told all and described no more: over");
    assert!(!again.holds(100, 1) && again.holds(101, 1));
}

#[cfg(test)]
#[test]
fn helper_dismissed_rows_read_a_later_format_and_keep_the_newest() {
    let _sb = marspot_term::test_env::sandbox_state_dir();
    let lines: String = (1..=DISMISSED_CAP as u64 + 6).map(|s| format!("{s} 7 later-field\n")).collect();
    std::fs::write(record_path(), format!("v2 something\n{lines}")).unwrap();
    let mut d = Dismissed::default();
    d.load_once();
    assert_eq!(d.rows.len(), DISMISSED_CAP, "every row read, a field it does not know ignored");
    assert!(!d.holds(6, 7) && d.holds(7, 7) && d.holds(DISMISSED_CAP as u64 + 6, 7), "the newest kept");
    d.ended(7);
    assert!(d.holds(7, 7), "a row of a known run outlives its pane's end here");
    d.add(9_000, 0);
    d.ended(9_000);
    assert!(!d.holds(9_000, 0), "one of no run goes with its pane: a pane given the id later shows");
    d.write_if_changed();
    let text = std::fs::read_to_string(record_path()).unwrap();
    assert_eq!(text.lines().next(), Some(HEADER));
}
