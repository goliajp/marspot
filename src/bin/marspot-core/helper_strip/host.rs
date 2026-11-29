//! A pane with panes under it: how many rows its strip has, and what
//! is listed in it.
//!
//! What is listed is worked out from state alone, whenever that state
//! changes: every pane under it as the core's record of parents says,
//! described by the shell's row for it where the shell has one, and
//! the rows the shell keeps of helpers whose panes are gone (or ended
//! here, before the shell says so), but the rows the user cleared.  How
//! a pane came to be under it plays no part.

use super::compose::{Arrow, Drawn, Row, State};
use super::height::{rows_for, Height, Merge, Said};
use super::native_list::{self, Columns};
use super::theme::Theme;
use marspot::shell_proto::{HelperStrip, StripAgent, StripRow, StripState, HELPER_STRIP_ROWS};
use marspot_term::grid::Grid;

/// What a strip lists.
#[derive(Default, PartialEq)]
struct Listed {
    /// In the order the shell gave, the panes it has not told of last.
    rows: Vec<StripRow>,
    /// What each is called in the list.
    labels: Vec<String>,
    /// How many of them are panes.
    panes: usize,
    /// The shell listed some, and the user cleared every one.
    cleared: bool,
}

#[derive(Default)]
pub(super) struct Host {
    pub height: Height,
    batch: u64,
    /// One of the batch was seen at work or not yet ended, or a pane is
    /// listed.  A batch first heard of with all its rows ended takes no
    /// rows: they go in a moment.
    alive: bool,
    listed: Listed,
    /// The agent in its pane, as the shell says; None: it has not.
    pub agent: Option<StripAgent>,
    /// A session an earlier core left short of rows: its height holds
    /// until the shell has told what it lists.
    pub found: bool,
    look: Look,
    /// Whether the agent's own list is there, as the height takes it.
    pub merge: Merge,
    pub drawn: Drawn,
    /// One is at work and its figures change by the second.
    pub ticks: bool,
    /// The size its helpers are to have, and since when.
    pub block: Option<((u16, u16), std::time::Instant)>,
    /// The cells of its pane when it was last laid out, with the strip's.
    pub cells: Option<(u16, u16)>,
    /// The strip last written to the log (dev seam).
    pub dumped: u64,
}

/// What a strip's rows are made of: the panes under it, the shell's
/// record of it, the shell's row of a pane in another record (one moved
/// under it from elsewhere), a row for a pane the shell has said
/// nothing of yet, the panes whose rows the user cleared and the panes
/// that ended here.
pub(super) struct Sources<'a, 'r> {
    pub panes: &'a [u64],
    pub record: Option<&'r HelperStrip>,
    pub others: &'a dyn Fn(u64) -> Option<&'r StripRow>,
    pub bare: &'a dyn Fn(u64) -> StripRow,
    pub dismissed: &'a dyn Fn(u64) -> bool,
    pub ended: &'a dyn Fn(u64) -> bool,
}

/// What an agent's screen says of how to draw.
#[derive(Default)]
struct Look {
    /// The session and the frame of it this is of.
    of: Option<(u64, u64)>,
    theme: Option<&'static Theme>,
    native: Option<Columns>,
}

fn state(r: &StripRow) -> State {
    match r.state {
        StripState::Preparing | StripState::Working => State::Running,
        StripState::Waiting => State::Awaiting,
        StripState::Question => State::Asked,
        StripState::Idle => State::Idle,
        StripState::Exited => State::Done,
        StripState::Stopped => State::Stopped,
        StripState::Unknown(_) if r.running_since_ms.is_some() => State::Running,
        StripState::Unknown(_) => State::Done,
    }
}

impl Host {
    pub(super) fn found(rows: u16) -> Self {
        Self { height: Height::found(rows), found: true, ..Self::default() }
    }

    /// Work the rows out again.  Every pane under it is listed but one
    /// the user cleared; a row of the shell's for a pane that is not
    /// under it only when its pane is gone: the shell says so, or the
    /// helper's pane ended here.  Past the cap, rows of panes gone go
    /// first.  Whether what is listed changed.
    pub(super) fn relist(&mut self, src: &Sources<'_, '_>) -> bool {
        if let Some(r) = src.record.filter(|r| r.batch != self.batch) {
            self.batch = r.batch;
            self.alive = false;
        }
        let mut rows: Vec<StripRow> = Vec::new();
        for r in src.record.map_or(&[][..], |r| &r.rows[..]) {
            let pane = src.panes.contains(&r.sid);
            let gone = !pane && (r.gone || (!r.plain && (src.ended)(r.sid)));
            // a record is another process's word: a pane is listed once
            if (pane || gone) && !(src.dismissed)(r.sid) && !rows.iter().any(|o| o.sid == r.sid) {
                rows.push(StripRow { gone: !pane, ..r.clone() });
            }
        }
        for &sid in src.panes {
            if !rows.iter().any(|r| r.sid == sid) && !(src.dismissed)(sid) {
                rows.push((src.others)(sid).map_or_else(|| (src.bare)(sid), |r| StripRow { gone: false, ..r.clone() }));
            }
        }
        while rows.len() > HELPER_STRIP_ROWS
            && let Some((i, _)) = rows.iter().enumerate().filter(|(_, r)| r.gone).min_by_key(|(_, r)| r.ended_ms)
        {
            rows.remove(i);
        }
        rows.truncate(HELPER_STRIP_ROWS);
        self.alive |= !src.panes.is_empty()
            || rows.iter().any(|r| r.running_since_ms.is_some() || !matches!(state(r), State::Done | State::Stopped));
        let twice = |r: &StripRow| rows.iter().filter(|o| o.name == r.name).count() > 1;
        let labels = rows
            .iter()
            .map(|r| match r.number {
                Some(n) if twice(r) => format!("{} {n:04}", r.name),
                _ => r.name.clone(),
            })
            .collect();
        let cleared = rows.is_empty() && src.record.is_some_and(|r| !r.is_empty());
        let panes = rows.iter().filter(|r| !r.gone).count();
        self.agent = src.record.filter(|r| !r.is_empty()).map(|r| r.parent_agent);
        let listed = Listed { rows, labels, panes, cleared };
        let changed = listed != self.listed;
        self.listed = listed;
        changed
    }

    /// Relist from `record` alone, no pane being under it.
    #[cfg(test)]
    pub(super) fn heard(&mut self, record: &HelperStrip) {
        let bare = |sid| StripRow { sid, ..record.rows[0].clone() };
        self.relist(&Sources { panes: &[], record: Some(record), others: &|_| None, bare: &bare, dismissed: &|_| false, ended: &|_| false });
    }

    /// How many of its rows are panes: what the title's `+N` says.
    #[cfg(test)]
    pub(super) fn panes(&self) -> usize {
        self.listed.panes
    }

    /// How many rows it lists, panes and helpers gone.
    pub(super) fn listed(&self) -> usize {
        self.listed.rows.len()
    }

    /// What its rows come to; `counted`: the panes' parents are known;
    /// `told`: the shell said what it lists; `inline`: the agent draws
    /// on its main screen.
    pub(super) fn said(&self, counted: bool, told: bool, inline: bool) -> Said {
        if !counted || (self.found && !told) {
            return Said::Unknown;
        }
        let l = &self.listed;
        if l.rows.is_empty() {
            return if l.cleared { Said::Cleared } else { Said::Nothing };
        }
        let works = l.rows.iter().any(|r| r.running_since_ms.is_some());
        let n = if self.alive { l.rows.len() } else { l.panes };
        Said::Rows { works, need: rows_for(n, self.merge.merged(), inline) }
    }

    /// The rows to list at `now_ms`.
    pub(super) fn rows<'a>(&'a self, now_ms: u64, out: &mut [Row<'a>; HELPER_STRIP_ROWS]) -> usize {
        let l = &self.listed;
        for (i, (r, label)) in l.rows.iter().zip(&l.labels).enumerate() {
            out[i] = Row {
                name: label,
                named: false,
                task: &r.task,
                state: state(r),
                elapsed_ms: (!r.plain).then(|| r.elapsed_ms(now_ms)),
                tokens: r.tokens,
                arrow: if r.had_tool { Arrow::Down } else { Arrow::Up },
            };
        }
        l.rows.len()
    }

    /// The pane listed `i`th.
    pub(super) fn sid_at(&self, i: usize) -> Option<u64> {
        self.listed.rows.get(i).map(|r| r.sid)
    }

    /// How the one listed `i`th is.
    pub(super) fn state_at(&self, i: usize) -> Option<State> {
        self.listed.rows.get(i).map(state)
    }

    /// Where pane `sid` is listed.
    pub(super) fn index_of(&self, sid: u64) -> Option<usize> {
        self.listed.rows.iter().position(|r| r.sid == sid)
    }

    /// The agent the shell says pane `sid`, listed here, runs.
    pub(super) fn agent_of(&self, sid: u64) -> Option<StripAgent> {
        self.listed.rows.iter().find(|r| r.sid == sid).map(|r| r.agent)
    }

    /// The panes it lists that helpers run in.
    pub(super) fn helpers(&self) -> impl Iterator<Item = u64> + '_ {
        self.listed.rows.iter().filter(|r| !r.plain && !r.gone).map(|r| r.sid)
    }

    /// Whether what it lists changes by the second.
    /// Whether the agent's own list was seen on its screen.
    #[cfg(test)]
    pub(super) fn native_seen(&self) -> bool {
        self.look.native.is_some() || self.merge.merged()
    }

    pub(super) fn ticking(&self) -> bool {
        self.listed.rows.iter().any(|r| r.running_since_ms.is_some() && state(r) == State::Running)
    }

    /// Look at the screen of the pane: whether the agent's own list is
    /// on it.  Once per frame of it, as for drawing.
    pub(super) fn glance(&mut self, screen: &Grid, of: (u64, u64), scrolled: bool, now: std::time::Instant) {
        let native = self.look(screen, of, scrolled).1;
        if !scrolled {
            self.merge.saw(native.is_some(), now);
        }
        self.merge.settle(now);
    }

    /// The theme to draw in and the columns of the agent's own list,
    /// read from its screen once per frame of it.  A screen that shows
    /// its history says neither.
    pub(super) fn look(&mut self, screen: &Grid, of: (u64, u64), scrolled: bool) -> (&'static Theme, Option<Columns>) {
        if self.look.of != Some(of) && !scrolled {
            self.look.of = Some(of);
            let claude = self.agent == Some(StripAgent::Claude);
            self.look.native = claude.then(|| native_list::find(screen)).flatten().and_then(|n| n.columns);
            if claude && let Some(t) = Theme::of_screen(screen) {
                self.look.theme = Some(t);
            }
        }
        let light = marspot_term::palette::current_id() == marspot_term::palette::ThemeId::Light;
        (self.look.theme.unwrap_or_else(|| Theme::for_paper(light)), self.look.native.filter(|_| !scrolled))
    }
}
