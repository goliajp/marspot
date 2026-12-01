//! The switch rules: one table of what marspot does when something
//! would move a pane to another account, by what the person at that
//! pane is doing.
//!
//! Rows are the triggers: fifteen automatic paths (`A*` for claude,
//! `B*` codex, `C*` gemini, `D*` kimi) and the person's own four
//! (`M*`).  Columns are the person's state ([`Col`]).  A cell is
//! [`Cell::Direct`] (move as the path does today), [`Cell::Countdown`]
//! (move after a short countdown the person can cancel),
//! [`Cell::Hold`] (not this time; judged again once the state ends),
//! [`Cell::NotApplicable`] (the state cannot arise for that path; held
//! if it ever does) or [`Cell::AfterLock`] (the person's own move,
//! queued behind marspot's lock on the pane).
//!
//! [`may_move_unasked`] is the only way to a [`Permit`].  Pure: no
//! files, no clocks, no threads.

/// What would move the pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Row {
    /// claude refused or out (a want of Fable alone included)
    A1,
    /// claude's lost login taken as out
    A2,
    /// a login about to lapse
    A3,
    /// claude leaving early: its account will not last two hours
    A4,
    /// claude's planner switching on its schedule
    A5,
    /// claude's core moving a resting pane
    A6,
    /// claude spreading by value
    A7,
    /// a claude helper refused
    A8,
    /// claude's cold restore going to another account
    A9,
    /// codex out
    B1,
    /// codex resting move
    B2,
    /// codex stopping paid use
    B3,
    /// gemini model refused
    C1,
    /// kimi out
    D1,
    /// kimi resting move
    D2,
    /// claude badge click or menu (the person)
    M1,
    /// claude `/model` confirmed (the person)
    M2,
    /// codex, gemini or kimi badge or menu (the person)
    M3,
    /// hand-off to another agent (the person)
    M4,
}

impl Row {
    pub const ALL: [Row; 19] = [
        Row::A1, Row::A2, Row::A3, Row::A4, Row::A5, Row::A6, Row::A7, Row::A8, Row::A9,
        Row::B1, Row::B2, Row::B3, Row::C1, Row::D1, Row::D2,
        Row::M1, Row::M2, Row::M3, Row::M4,
    ];

    /// The row's id as the logs write it.
    pub fn id(self) -> &'static str {
        const IDS: [&str; 19] = ["A1", "A2", "A3", "A4", "A5", "A6", "A7", "A8", "A9", "B1", "B2", "B3", "C1", "D1", "D2", "M1", "M2", "M3", "M4"];
        IDS[self as usize]
    }

    /// A move the person did not ask for.
    pub fn automatic(self) -> bool {
        (self as usize) < 15
    }
}

/// What the person at the pane is doing, in the order the columns are
/// written.  A pane in several is in the first of
/// P5, P4a, P1, P2, P4b, P3, P0 ([`PersonState::col`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Col {
    /// none of the others
    P0,
    /// the person started this agent in the pane by hand
    P1,
    /// the person placed the pane (badge, menu, `/model`), still standing
    P2,
    /// the person is typing, or a turn is running
    P3,
    /// the pane is in a login flow
    P4a,
    /// the pane's account login has lapsed or is about to
    P4b,
    /// marspot holds the pane (a scripted run in flight or queued)
    P5,
}

impl Col {
    pub const ALL: [Col; 7] = [Col::P0, Col::P1, Col::P2, Col::P3, Col::P4a, Col::P4b, Col::P5];

    pub fn id(self) -> &'static str {
        ["P0", "P1", "P2", "P3", "P4a", "P4b", "P5"][self as usize]
    }

    /// Why a hold in this column holds.
    fn why(self) -> Why {
        match self {
            Col::P0 => Why::Rule,
            Col::P1 => Why::StartedByHand,
            Col::P2 => Why::Picked,
            Col::P3 => Why::AtWork,
            Col::P4a => Why::LoggingIn,
            Col::P4b => Why::LoginLapsed,
            Col::P5 => Why::Locked,
        }
    }
}

/// One cell of the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    Direct,
    Countdown,
    Hold,
    NotApplicable,
    AfterLock,
}

impl Cell {
    pub fn word(self) -> &'static str {
        match self {
            Cell::Direct => "direct",
            Cell::Countdown => "countdown",
            Cell::Hold => "hold",
            Cell::NotApplicable => "n/a",
            Cell::AfterLock => "after_lock",
        }
    }
}

use Cell::{AfterLock as Q, Countdown as C, Direct as D, Hold as H, NotApplicable as N};

/// The table, rows in [`Row::ALL`] order, columns in [`Col::ALL`] order.
pub const RULES: [[Cell; 7]; 19] = [
    //   P0 P1 P2 P3 P4a P4b P5
    [C, H, H, C, H, C, H], // A1
    [C, H, H, C, H, C, H], // A2
    [H, H, H, H, H, H, H], // A3
    [C, H, H, H, H, C, H], // A4
    [C, H, H, H, H, C, H], // A5
    [C, H, H, H, H, C, H], // A6
    [C, H, H, H, H, C, H], // A7
    [D, N, H, D, H, D, H], // A8
    [D, N, H, N, N, H, D], // A9
    [C, H, H, C, H, C, H], // B1
    [C, H, H, H, H, C, H], // B2
    [C, H, H, C, H, C, H], // B3
    [C, H, H, C, H, C, H], // C1
    [C, H, H, C, H, C, H], // D1
    [C, H, H, H, H, C, H], // D2
    [D, D, D, D, D, D, Q], // M1
    [D, D, D, D, D, D, Q], // M2
    [D, D, D, D, D, D, Q], // M3
    [D, D, D, D, D, D, Q], // M4
];

pub fn cell(row: Row, col: Col) -> Cell {
    RULES[row as usize][col as usize]
}

/// The person's state at one pane: for each column, since when (unix
/// seconds) it holds, `None` when it does not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PersonState {
    pub locked: Option<i64>,
    pub logging_in: Option<i64>,
    pub started_by_hand: Option<i64>,
    pub picked: Option<i64>,
    pub login_lapsed: Option<i64>,
    pub at_work: Option<i64>,
}

impl PersonState {
    /// The column the pane is judged in: the first that holds of
    /// P5, P4a, P1, P2, P4b, P3, else P0.
    pub fn col(&self) -> Col {
        let order = [
            (self.locked, Col::P5),
            (self.logging_in, Col::P4a),
            (self.started_by_hand, Col::P1),
            (self.picked, Col::P2),
            (self.login_lapsed, Col::P4b),
            (self.at_work, Col::P3),
        ];
        order.into_iter().find(|(s, _)| s.is_some()).map_or(Col::P0, |(_, c)| c)
    }

    /// Since when the pane has been in `col`; `None` for P0.
    pub fn since(&self, col: Col) -> Option<i64> {
        match col {
            Col::P0 => None,
            Col::P1 => self.started_by_hand,
            Col::P2 => self.picked,
            Col::P3 => self.at_work,
            Col::P4a => self.logging_in,
            Col::P4b => self.login_lapsed,
            Col::P5 => self.locked,
        }
    }
}

/// Why a move does not happen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Why {
    /// the row's own rule for a pane in no particular state
    Rule,
    StartedByHand,
    Picked,
    AtWork,
    LoggingIn,
    LoginLapsed,
    Locked,
    /// the state cannot arise for this path, and it did
    NotApplicable,
    /// the person's own move, which this function does not judge
    Asked,
}

impl Why {
    pub fn word(self) -> &'static str {
        match self {
            Why::Rule => "rule",
            Why::StartedByHand => "started_by_hand",
            Why::Picked => "picked",
            Why::AtWork => "at_work",
            Why::LoggingIn => "logging_in",
            Why::LoginLapsed => "login_lapsed",
            Why::Locked => "locked",
            Why::NotApplicable => "not_applicable",
            Why::Asked => "asked",
        }
    }
}

/// Leave to make one automatic move; only [`may_move_unasked`] makes one.
#[derive(Debug, PartialEq, Eq)]
pub struct Permit {
    row: Row,
    col: Col,
    countdown: bool,
}

impl Permit {
    pub fn row(&self) -> Row {
        self.row
    }

    pub fn col(&self) -> Col {
        self.col
    }

    /// The person gets a countdown to cancel it first.
    pub fn countdown(&self) -> bool {
        self.countdown
    }
}

/// Why an account move is made: the person asked for it, or the table
/// let an automatic one go.  Every move's executor takes one, so an
/// automatic path that skipped the table has nothing to give it.
#[derive(Debug, PartialEq, Eq)]
pub enum Leave {
    Asked,
    Unasked(Permit),
}

/// The answer for one automatic move.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Move(Permit),
    Hold { col: Col, why: Why },
}

impl Verdict {
    pub fn word(&self) -> &'static str {
        match self {
            Verdict::Move(p) if p.countdown => "countdown",
            Verdict::Move(_) => "direct",
            Verdict::Hold { .. } => "hold",
        }
    }
}

/// May the path `row` move the pane of person state `p` without being
/// asked?  The person's own rows (M1–M4) are not moves unasked and are
/// answered `Hold` with [`Why::Asked`].
pub fn may_move_unasked(row: Row, p: &PersonState) -> Verdict {
    let col = p.col();
    if !row.automatic() {
        return Verdict::Hold { col, why: Why::Asked };
    }
    match cell(row, col) {
        Cell::Direct => Verdict::Move(Permit { row, col, countdown: false }),
        Cell::Countdown => Verdict::Move(Permit { row, col, countdown: true }),
        Cell::Hold => Verdict::Hold { col, why: col.why() },
        Cell::NotApplicable => Verdict::Hold { col, why: Why::NotApplicable },
        Cell::AfterLock => Verdict::Hold { col, why: Why::Asked },
    }
}

/// The table as text, one line per row: what the golden file holds.
pub fn render() -> String {
    let mut out = String::from("row");
    for c in Col::ALL {
        out.push('\t');
        out.push_str(c.id());
    }
    out.push('\n');
    for r in Row::ALL {
        out.push_str(r.id());
        for c in Col::ALL {
            out.push('\t');
            out.push_str(cell(r, c).word());
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
#[path = "rules_tests.rs"]
mod tests;
