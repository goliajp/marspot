//! The card over a pane marspot itself is driving: what it is doing,
//! which pane, why, its steps with the one running marked, and that the
//! pane takes no input until it is over.  On a failure the same card
//! names the step and the reason and says input is back.
//!
//! Centred in the pane and opaque, so what the pane shows under it
//! never reads through.  Nothing on it moves: the mark on the running
//! step is a glyph, and the elapsed time is whole seconds, redrawn by
//! whoever draws the frame when the second changes.  Sizes come from
//! the cell (already in physical pixels) and `chrome::px`, so it draws
//! the same at every display scale.

use std::fmt::Write as _;

use super::panel_palette as palette;
use super::pane_notice::wrap;
use super::Panel;
use crate::pane_message::width;
use crate::shell_proto::{BusyEnd, BusyStepKind, BusyVerb, BusyWhy, PaneBusy, PaneFree};
use crate::ui::core::{Backdrop, ViewPainter, ViewStyle};
use crate::ui::strings::{self, t, Arg, Msg};
use crate::ui::theme::spec::{self, chrome, panel};
use marspot_term::layout::Rect;

/// The most lines drawn; what does not fit is cut.
pub const MAX_LINES: usize = 14;

/// How a line is drawn, carried as its first character so the card's
/// text stays one string.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(super) enum Role {
    Head = 1,
    Failed = 2,
    Detail = 3,
    Done = 4,
    Now = 5,
    Later = 6,
    Foot = 7,
}

impl Role {
    fn of(c: char) -> Option<Self> {
        use Role::*;
        [Head, Failed, Detail, Done, Now, Later, Foot].into_iter().find(|r| *r as u32 == c as u32)
    }
    fn colour(self) -> [f32; 4] {
        match self {
            Role::Head | Role::Now => palette::fg(),
            Role::Failed => palette::danger(),
            Role::Detail | Role::Foot => palette::fg_sec(),
            Role::Done => palette::fg_muted(),
            Role::Later => palette::fg_faint(),
        }
    }
}

/// What the card shows: a sequence running, or one that failed (with
/// what it was running, when that is known).
pub enum CardState<'a> {
    Busy(&'a PaneBusy),
    Failed(Option<&'a PaneBusy>, &'a PaneFree),
}

/// `path` with the home directory written `~`.
pub fn tilde(path: &str, home: &str) -> String {
    match path.strip_prefix(home) {
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => format!("~{rest}"),
        _ => path.to_string(),
    }
}

fn verb(v: BusyVerb) -> &'static str {
    t(match v {
        BusyVerb::Working => Msg::BusyWorking,
        BusyVerb::Restoring => Msg::BusyRestoring,
        BusyVerb::SwitchingAccount => Msg::BusySwitchingAccount,
        BusyVerb::RefreshingCodex => Msg::BusyRefreshingCodex,
        BusyVerb::ReopeningKept => Msg::BusyReopeningKept,
        BusyVerb::StartingHelper => Msg::BusyStartingHelper,
        BusyVerb::QuittingCodex => Msg::BusyQuittingCodex,
        BusyVerb::Resuming => Msg::BusyResuming,
    })
}

fn why(b: &PaneBusy) -> Option<String> {
    let (a, z) = (b.why_a.as_str(), b.why_b.as_str());
    Some(match b.why {
        BusyWhy::None => return None,
        BusyWhy::MachineRestarted => t(Msg::WhyMachineRestarted).to_string(),
        BusyWhy::KeptGone => t(Msg::WhyKeptGone).to_string(),
        BusyWhy::Idle => t(Msg::WhyIdle).to_string(),
        BusyWhy::AccountOut => strings::text(Arg::WhyAccountOut { from: a, to: z }),
        BusyWhy::AccountAsked => strings::text(Arg::WhyAccountAsked(z)),
        BusyWhy::CodexUpdate => strings::text(Arg::WhyCodexUpdate { from: a, to: z }),
        BusyWhy::HelperAsked => strings::text(Arg::WhyHelperAsked(a)),
        BusyWhy::AccountMoved => strings::text(Arg::WhyAccountMoved { from: a, to: z }),
    })
}

fn step(kind: BusyStepKind, arg: &str, home: &str) -> String {
    match kind {
        BusyStepKind::Label => arg.to_string(),
        BusyStepKind::StartShell => strings::text(Arg::StepStartShell(&tilde(arg, home))),
        BusyStepKind::ApplyLaunchArgs => t(Msg::StepApplyLaunchArgs).to_string(),
        BusyStepKind::ResumeConversation => strings::text(Arg::StepResume(arg)),
        BusyStepKind::NoticeSent => t(Msg::StepNoticeSent).to_string(),
        BusyStepKind::QuitAgent => strings::text(Arg::StepQuit(arg)),
        BusyStepKind::StartOn => strings::text(Arg::StepStartOn(arg)),
        BusyStepKind::WaitIdle => t(Msg::StepWaitIdle).to_string(),
        BusyStepKind::StartAgent => strings::text(Arg::StepStartAgent(arg)),
        BusyStepKind::FirstScreen => t(Msg::StepFirstScreen).to_string(),
        BusyStepKind::HandTask => t(Msg::StepHandTask).to_string(),
    }
}

pub(super) fn line(out: &mut String, role: Role, text: &str) {
    if !out.is_empty() {
        out.push('\n');
    }
    out.push(char::from(role as u8));
    out.push_str(text);
}

/// The pane line: `name #code · agent · model · ~/dir`, leaving out
/// what is not known.
fn pane_line(pane: &str, b: Option<&PaneBusy>, home: &str) -> String {
    let dir = b.map(|b| tilde(&b.dir, home)).unwrap_or_default();
    let parts = [pane, b.map_or("", |b| b.agent.as_str()), b.map_or("", |b| b.model.as_str()), dir.as_str()];
    parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join(" · ")
}

/// The card's text for `state` over pane `pane` (its name and code), at
/// wall clock `now_ms`; each line starts with its role.
pub fn card_text(state: &CardState<'_>, pane: &str, home: &str, now_ms: u64) -> String {
    let mut out = String::new();
    match state {
        CardState::Busy(b) => {
            let secs = now_ms.saturating_sub(b.started_ms) / 1000;
            let mut head = verb(b.verb).to_string();
            let _ = write!(head, "  ");
            let _ = strings::write(&mut head, Arg::BusyElapsed(secs));
            line(&mut out, Role::Head, &head);
            line(&mut out, Role::Detail, &pane_line(pane, Some(b), home));
            if let Some(w) = why(b) {
                line(&mut out, Role::Detail, &w);
            }
            for (i, s) in b.steps.iter().enumerate() {
                let (role, mark) = match i.cmp(&(b.current as usize)) {
                    std::cmp::Ordering::Less => (Role::Done, '✓'),
                    std::cmp::Ordering::Equal => (Role::Now, '▸'),
                    std::cmp::Ordering::Greater => (Role::Later, '·'),
                };
                line(&mut out, role, &format!("{mark} {}", step(s.kind, &s.arg, home)));
            }
            line(&mut out, Role::Foot, t(Msg::BusyInputLocked));
        }
        CardState::Failed(b, f) => {
            let head = b.map_or(t(Msg::BusyWorking), |b| verb(b.verb));
            line(&mut out, Role::Head, head);
            line(&mut out, Role::Detail, &pane_line(pane, *b, home));
            let at = b.and_then(|b| b.steps.get(f.step as usize)).map(|s| step(s.kind, &s.arg, home)).unwrap_or_default();
            let reason = match f.end {
                BusyEnd::TimedOut => t(Msg::BusyEndTimedOut),
                BusyEnd::Cancelled => t(Msg::BusyEndCancelled),
                BusyEnd::OverBound => t(Msg::BusyEndOverBound),
                BusyEnd::Failed | BusyEnd::Done => t(Msg::BusyEndFailed),
            };
            let reason = if f.detail.is_empty() { reason.to_string() } else { format!("{reason} ({})", f.detail) };
            let said = if at.is_empty() { reason } else { strings::text(Arg::BusyFailedAt { step: &at, why: &reason }) };
            line(&mut out, Role::Failed, &said);
            line(&mut out, Role::Foot, t(Msg::BusyInputUnlocked));
        }
    }
    out
}

/// Where the card stands, and its lines (role, text) after wrapping.
pub struct BusyLayout {
    pub card: Rect,
    pad: f64,
    lines: Vec<(Role, String)>,
}

/// The card of `text` centred in the pane whose grid starts at
/// `(inner_x, inner_y)` and is `cols × rows` cells; none in a pane too
/// small to hold one.
pub fn layout(text: &str, (inner_x, inner_y): (f32, f32), (cols, rows): (u16, u16), (cell_w, cell_h): (f32, f32)) -> Option<BusyLayout> {
    if cols < 12 || rows < 3 {
        return None;
    }
    let mut lines = Vec::new();
    for raw in text.lines() {
        let mut chars = raw.chars();
        let (role, body) = match chars.next().and_then(Role::of) {
            Some(r) => (r, chars.as_str()),
            None => (Role::Detail, raw),
        };
        lines.extend(wrap(body, cols - 4).into_iter().map(|l| (role, l)));
    }
    lines.truncate(MAX_LINES.min(rows as usize - 1));
    let widest = lines.iter().map(|(_, l)| width(l)).max().unwrap_or(0) as f64 * cell_w as f64;
    let pad = (cell_h * 0.6).max(chrome::px(chrome::SEARCH_PAD_MIN) as f32) as f64;
    let (w, h) = (widest + 2.0 * pad, spec::snap(lines.len() as f64 * cell_h as f64) + 2.0 * pad);
    let (pane_w, pane_h) = (cols as f64 * cell_w as f64, rows as f64 * cell_h as f64);
    let card = Rect {
        x: spec::snap(inner_x as f64 + ((pane_w - w) / 2.0).max(0.0)),
        y_top: spec::snap(inner_y as f64 + ((pane_h - h) / 2.0).max(0.0)),
        w,
        h,
    };
    Some(BusyLayout { card, pad, lines })
}

pub fn paint_pane_busy(p: &mut ViewPainter, text: &str, inner: (f32, f32), grid: (u16, u16)) {
    let Some(l) = layout(text, inner, grid, (p.cell_w, p.cell_h)) else { return };
    let card = Panel::new(
        l.card,
        ViewStyle {
            bg: palette::frame_bg(),
            border_color: palette::frame_border(),
            border_width: panel::BORDER_PX,
            corner_radius: chrome::px(chrome::POPOVER_RADIUS) as f32,
            shadow_blur: chrome::px(chrome::POPOVER_SHADOW_BLUR) as f32,
            shadow_alpha: panel::SHADOW_ALPHA,
            backdrop: Backdrop::None,
            padding: 0.0,
        },
        l.pad,
    );
    card.paint(p, |p| {
        let content = card.content_rect();
        for (i, (role, text)) in l.lines.iter().enumerate() {
            let baseline = content.y_top as f32 + i as f32 * p.cell_h + p.ascent;
            p.text(content.x as f32, baseline, text, role.colour());
        }
    });
}

#[cfg(test)]
#[path = "pane_busy_tests.rs"]
mod tests;
