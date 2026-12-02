//! The `panes` collection: one row per pane, as the sidebar shows it.

use crate::caps::{BADGE_BYTES, BADGES, LABEL_BYTES, SESSION_ID_BYTES, cut_bytes};
use crate::wire::{Body, DecodeError, Fields, text, uint, uint_as};

/// What runs in a pane.  Values are frozen; one this side does not know
/// is kept as its number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneKind {
    Shell,
    Agent,
    Shadow,
    Other(u64),
}

impl PaneKind {
    fn wire(self) -> u64 {
        match self {
            PaneKind::Shell => 1,
            PaneKind::Agent => 2,
            PaneKind::Shadow => 3,
            PaneKind::Other(n) => n,
        }
    }
    fn of(n: u64) -> Self {
        match n {
            1 => PaneKind::Shell,
            2 => PaneKind::Agent,
            3 => PaneKind::Shadow,
            n => PaneKind::Other(n),
        }
    }
}

/// Why a pane has to be handled at the desk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeskReason {
    UnknownDialog,
    Login,
    UpdatePrompt,
    Other(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneState {
    Busy,
    AwaitingApproval,
    Asked,
    Idle,
    Dormant,
    NeedsDesk(DeskReason),
    Other(u64),
}

impl PaneState {
    fn wire(self) -> (u64, u64) {
        match self {
            PaneState::Busy => (1, 0),
            PaneState::AwaitingApproval => (2, 0),
            PaneState::Asked => (3, 0),
            PaneState::Idle => (4, 0),
            PaneState::Dormant => (5, 0),
            PaneState::NeedsDesk(r) => (
                6,
                match r {
                    DeskReason::UnknownDialog => 1,
                    DeskReason::Login => 2,
                    DeskReason::UpdatePrompt => 3,
                    DeskReason::Other(n) => n,
                },
            ),
            PaneState::Other(n) => (n, 0),
        }
    }
    fn of(n: u64, reason: u64) -> Self {
        match n {
            1 => PaneState::Busy,
            2 => PaneState::AwaitingApproval,
            3 => PaneState::Asked,
            4 => PaneState::Idle,
            5 => PaneState::Dormant,
            6 => PaneState::NeedsDesk(match reason {
                1 => DeskReason::UnknownDialog,
                2 => DeskReason::Login,
                3 => DeskReason::UpdatePrompt,
                n => DeskReason::Other(n),
            }),
            n => PaneState::Other(n),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Badge {
    pub text: String,
    /// 0xRRGGBBAA
    pub rgba: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneRow {
    pub id: u64,
    pub window: u64,
    pub parent: Option<u64>,
    pub order: u32,
    pub name: String,
    pub title: String,
    pub kind: PaneKind,
    /// The agent kind's frozen wire value (0 none or other, 1 claude,
    /// 2 codex, 3 gemini, 4 kimi).
    pub agent: u8,
    pub state: PaneState,
    pub badges: Vec<Badge>,
    /// The agent session the pane holds (its conversation's name);
    /// empty for none.
    pub session: String,
    pub rev: u64,
}

const ID: u64 = 1;
const WINDOW: u64 = 2;
const PARENT: u64 = 3;
const ORDER: u64 = 4;
const NAME: u64 = 5;
const TITLE: u64 = 6;
const KIND: u64 = 7;
const AGENT: u64 = 8;
const STATE: u64 = 9;
const REASON: u64 = 10;
const BADGE: u64 = 11;
const REV: u64 = 12;
const SESSION: u64 = 13;

const B_TEXT: u64 = 1;
const B_RGBA: u64 = 2;

impl PaneRow {
    pub(crate) fn encode(&self, b: &mut Body) {
        b.uint(ID, self.id);
        b.uint_nz(WINDOW, self.window);
        b.opt_uint(PARENT, self.parent);
        b.uint_nz(ORDER, u64::from(self.order));
        b.text(NAME, cut_bytes(&self.name, LABEL_BYTES));
        b.text(TITLE, cut_bytes(&self.title, LABEL_BYTES));
        b.uint(KIND, self.kind.wire());
        b.uint_nz(AGENT, u64::from(self.agent));
        let (state, reason) = self.state.wire();
        b.uint(STATE, state);
        b.uint_nz(REASON, reason);
        for badge in self.badges.iter().take(BADGES) {
            let mut inner = Body::default();
            inner.text(B_TEXT, cut_bytes(&badge.text, BADGE_BYTES));
            inner.uint_nz(B_RGBA, u64::from(badge.rgba));
            b.nested(BADGE, &inner);
        }
        b.uint(REV, self.rev);
        b.text(SESSION, cut_bytes(&self.session, SESSION_ID_BYTES));
    }

    pub(crate) fn decode(body: &[u8]) -> Result<Self, DecodeError> {
        let mut r = PaneRow {
            id: 0,
            window: 0,
            parent: None,
            order: 0,
            name: String::new(),
            title: String::new(),
            kind: PaneKind::Other(0),
            agent: 0,
            state: PaneState::Other(0),
            badges: Vec::new(),
            session: String::new(),
            rev: 0,
        };
        let (mut state, mut reason) = (0, 0);
        for f in Fields::new(body) {
            let (tag, c) = f?;
            match tag {
                ID => r.id = uint(c)?,
                WINDOW => r.window = uint(c)?,
                PARENT => r.parent = Some(uint(c)?),
                ORDER => r.order = uint_as(c)?,
                NAME => r.name = text(c)?,
                TITLE => r.title = text(c)?,
                KIND => r.kind = PaneKind::of(uint(c)?),
                AGENT => r.agent = uint_as(c)?,
                STATE => state = uint(c)?,
                REASON => reason = uint(c)?,
                BADGE if r.badges.len() < BADGES => r.badges.push(badge(c)?),
                REV => r.rev = uint(c)?,
                SESSION => r.session = text(c)?,
                _ => {}
            }
        }
        r.state = PaneState::of(state, reason);
        Ok(r)
    }
}

fn badge(body: &[u8]) -> Result<Badge, DecodeError> {
    let mut b = Badge {
        text: String::new(),
        rgba: 0,
    };
    for f in Fields::new(body) {
        let (tag, c) = f?;
        match tag {
            B_TEXT => b.text = text(c)?,
            B_RGBA => b.rgba = uint_as(c)?,
            _ => {}
        }
    }
    Ok(b)
}
