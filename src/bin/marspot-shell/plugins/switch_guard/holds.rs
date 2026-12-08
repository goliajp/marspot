//! The panes of one agent a person placed, from its badge or menu, or
//! started the agent in themselves: the switch rules' P2 and P1.
//!
//! A start by hand holds until that process is gone, a turn the person
//! started ended after it (the agent's own word of the turn's end), a
//! refusal newer than the start reached it, or the week of its account
//! renewed.  A pick holds over
//! the new process the switch itself starts, until a refusal newer
//! than the pick or the week renewing.  Bounded by the panes: a pane
//! gone is forgotten.

use marspot_term::id_hash::IdMap;

use marspot_proc::ProcId;

/// Two readings of one week's end this close are the same week.
const SAME_WEEK_S: i64 = 86_400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum By {
    Pick,
    Hand(ProcId),
}

impl By {
    pub(crate) fn col(self) -> &'static str {
        match self {
            By::Pick => "P2",
            By::Hand(_) => "P1",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Hold {
    at: i64,
    by: By,
    profile: Option<u8>,
    /// When the account's week ends, as first read after the hold.
    renews: Option<i64>,
    /// What an agent started before this shows on the screen says
    /// nothing of the hold: it is the one a menu pick replaces.
    shown_from: i64,
}

/// Why a hold ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum End {
    Exited,
    TurnDone,
    Refused,
    WeekRenewed,
}

impl End {
    pub(crate) fn word(self) -> &'static str {
        match self {
            End::Exited => "exited",
            End::TurnDone => "turn_done",
            End::Refused => "refused",
            End::WeekRenewed => "week_renewed",
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Holds {
    by_pane: IdMap<u64, Hold>,
    pub(crate) dirty: bool,
}

impl Holds {
    pub(crate) fn note(&mut self, sid: u64, at: i64, by: By, profile: Option<u8>) {
        let h = Hold { at, by, profile, renews: None, shown_from: at };
        self.dirty |= self.by_pane.insert(sid, h) != Some(h);
    }

    /// Pane `sid` was handed here from another agent: the agent now on
    /// it replaced no agent of this kind, so every screen of it counts.
    pub(crate) fn shown_from_any(&mut self, sid: u64) {
        if let Some(h) = self.by_pane.get_mut(&sid).filter(|h| h.shown_from != 0) {
            h.shown_from = 0;
            self.dirty = true;
        }
    }

    pub(crate) fn held(&self, sid: u64) -> Option<(By, i64)> {
        self.by_pane.get(&sid).map(|h| (h.by, h.at))
    }

    pub(crate) fn release(&mut self, sid: u64) -> Option<By> {
        let h = self.by_pane.remove(&sid)?;
        self.dirty = true;
        Some(h.by)
    }

    /// Pane `sid` runs `id`, whose last turn the person started ended
    /// at `done`, when known: whether a start by hand there has ended.
    pub(crate) fn saw(&self, sid: u64, id: ProcId, done: Option<i64>) -> Option<End> {
        let h = self.by_pane.get(&sid)?;
        let By::Hand(started) = h.by else { return None };
        if started != id {
            return Some(End::Exited);
        }
        done.filter(|d| *d > h.at).map(|_| End::TurnDone)
    }

    /// A refusal at `at` reached pane `sid`: whether it ends the hold.
    pub(crate) fn refused(&self, sid: u64, at: i64) -> bool {
        self.by_pane.get(&sid).is_some_and(|h| at > h.at)
    }

    /// A refusal at `at` shown by an agent that started at `started`
    /// reached pane `sid`: whether it ends the hold.  An agent older
    /// than the hold is the one a pick is replacing, and what it shows
    /// says nothing of the account picked.
    pub(crate) fn refused_from(&self, sid: u64, at: i64, started: i64) -> bool {
        self.by_pane.get(&sid).is_some_and(|h| at > h.at && started >= h.shown_from)
    }

    /// The week of account `profile`, which pane `sid` is on, ends at
    /// `renews`: whether it renewed since the hold.
    pub(crate) fn week(&mut self, sid: u64, profile: u8, renews: i64) -> bool {
        let Some(h) = self.by_pane.get_mut(&sid) else { return false };
        if h.profile.is_some_and(|p| p != profile) {
            return false;
        }
        match h.renews {
            Some(first) => renews > first + SAME_WEEK_S,
            None => {
                (h.profile, h.renews) = (Some(profile), Some(renews));
                self.dirty = true;
                false
            }
        }
    }

    pub(crate) fn retain(&mut self, live: impl Fn(u64) -> bool) {
        let before = self.by_pane.len();
        self.by_pane.retain(|sid, _| live(*sid));
        self.dirty |= self.by_pane.len() != before;
    }

    /// How many panes a start by hand holds, and how many a pick.
    pub(crate) fn counts(&self) -> (usize, usize) {
        let hand = self.by_pane.values().filter(|h| matches!(h.by, By::Hand(_))).count();
        (hand, self.by_pane.len() - hand)
    }

    /// One line per pane: `sid at profile|- renews|- pick|hand:pid:start_us shown_from`.
    pub(crate) fn encode(&self) -> String {
        let opt = |v: Option<i64>| v.map_or("-".to_string(), |v| v.to_string());
        let mut lines: Vec<String> = self
            .by_pane
            .iter()
            .map(|(sid, h)| {
                let by = match h.by {
                    By::Pick => "pick".to_string(),
                    By::Hand(id) => format!("hand:{}:{}", id.pid, id.start_us),
                };
                format!("{sid}\t{}\t{}\t{}\t{by}\t{}\n", h.at, opt(h.profile.map(i64::from)), opt(h.renews), h.shown_from)
            })
            .collect();
        marspot_sort::all(&mut lines);
        lines.concat()
    }

    /// What [`Self::encode`] wrote; a line that does not read is dropped,
    /// and one written before `shown_from` was kept counts from the hold.
    pub(crate) fn decode(text: &str) -> Self {
        let by_pane = text
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.split('\t').collect();
                let (sid, at) = (f.first()?.parse().ok()?, f.get(1)?.parse().ok()?);
                let profile = f.get(2).and_then(|p| p.parse().ok());
                let renews = f.get(3).and_then(|p| p.parse().ok());
                let by = match *f.get(4)? {
                    "pick" => By::Pick,
                    w => {
                        let mut id = w.strip_prefix("hand:")?.split(':');
                        By::Hand(ProcId { pid: id.next()?.parse().ok()?, start_us: id.next()?.parse().ok()? })
                    }
                };
                let shown_from = f.get(5).and_then(|p| p.parse().ok()).unwrap_or(at);
                Some((sid, Hold { at, by, profile, renews, shown_from }))
            })
            .collect();
        Holds { by_pane, dirty: false }
    }
}
