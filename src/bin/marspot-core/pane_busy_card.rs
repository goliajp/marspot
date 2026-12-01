//! The text of the card over a locked or failed pane, kept between
//! frames: made again only when its elapsed second, its state or the
//! pane's name changes, and not looked at all while no pane has one.

use marspot::ui::components::pane_busy::{card_text, CardState};

use super::{now_ms, Busies, State};
use crate::*;

/// A card's text as last made, and what it was made from.
pub(super) struct Drawn {
    /// The elapsed second, `u64::MAX` for a failure.
    sec: u64,
    label: String,
    text: String,
}

impl Busies {
    /// Make the card over `sid` again for pane `label` at wall clock
    /// `wall`, when what it shows changed since it was last made.
    pub(super) fn refresh(&mut self, sid: u64, label: &str, wall: u64) {
        let Some(state) = self.0.get(&sid) else { return };
        let sec = match state {
            State::Locked(l) => wall.saturating_sub(l.busy.started_ms) / 1000,
            State::Failed(..) => u64::MAX,
        };
        if self.1.get(&sid).is_some_and(|d| d.sec == sec && d.label == label) {
            return;
        }
        let home = std::env::var("HOME").unwrap_or_default();
        let pane = match marspot_term::pane_code::known(sid) {
            Some(c) if !label.contains(&format!("#{c:04}")) => format!("{label} #{c:04}"),
            _ => label.to_string(),
        };
        let card = match state {
            State::Locked(l) => CardState::Busy(&l.busy),
            State::Failed(b, f) => CardState::Failed(b.as_ref(), f),
        };
        let text = card_text(&card, pane.trim(), &home, wall);
        self.1.insert(sid, Drawn { sec, label: label.to_string(), text });
    }

    /// The card over `sid` as last made, if it has one.
    pub(crate) fn card(&self, sid: u64) -> Option<&str> {
        if !self.0.contains_key(&sid) {
            return None;
        }
        self.1.get(&sid).map(|d| d.text.as_str())
    }
}

impl CoreApp {
    /// Before window `wi` is drawn: the cards over its first `cells`
    /// slots made again where they changed, slot `i` called `labels[i]`.
    pub(crate) fn busy_cards_refresh(&mut self, wi: usize, cells: usize, labels: &[String]) {
        if self.notices.busy.is_empty() {
            return;
        }
        let wall = now_ms();
        for i in 0..cells {
            let Some(sid) = self.shown_pane(wi, i).and_then(Pane::shelld_session_id) else { continue };
            self.notices.busy.refresh(sid, labels.get(i).map_or("", String::as_str), wall);
        }
    }
}
