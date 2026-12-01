//! The accounts panel with logins that need a person: a Claude login
//! ending within three days on an account at its limit, whose chip
//! stays the limit's, one that has ended, and a Codex login not renewed
//! for three weeks, at both display scales.  Baselines
//! `bench/ui/snapshots/accounts_login{,.2x}.png`.

use super::density_kit;
use super::panel_snapshot_tests::{accounts_data, snapshot};
use crate::layout::Layout;
use crate::render_metal::MetalRenderer;
use crate::ui::components::cc_usage_modal::{self, CcUsageAccountRender, CcUsageRender};
use crate::cc_usage::login::{mark_with, LoginTone};
use crate::ui::strings::{t, text, Arg, LoginNote, MonthDayTime, Msg};

fn mark(card: &mut CcUsageAccountRender, tone: LoginTone, note: LoginNote) {
    mark_with(card, tone, text(Arg::Login { who: "", note }));
}

fn accounts_with_logins(renderer: &mut MetalRenderer, layout: &Layout) {
    let (mut accounts, updated_label, clock) = accounts_data();
    assert_eq!(accounts[5].status_severity, 2, "the card at its limit");
    mark(&mut accounts[5], LoginTone::Soon, LoginNote::EndsAt(MonthDayTime { month: 11, day: 12, hour: 13, minute: 31 }));
    mark(&mut accounts[6], LoginTone::Urgent, LoginNote::Ended);
    mark(&mut accounts[9], LoginTone::Soon, LoginNote::Idle(22));
    let (cell_w, cell_h) = renderer.cell_dims();
    let rect = cc_usage_modal::panel_rect(accounts.len(), 2, layout.window_w, layout.window_h, cell_w, cell_h, layout.top_inset);
    renderer.set_cc_usage(Some(CcUsageRender { rect, updated_label, accounts, clock, pointer: None, surface: Default::default() }));
}

/// Two rows of five cards, so each note has a card's width.
#[test]
pub(super) fn panel_snapshot_accounts_login() {
    snapshot("accounts_login", 1700, 1500, accounts_with_logins);
}

#[test]
fn panel_snapshot_accounts_login_2x() {
    density_kit::at_scale(2.0, panel_snapshot_accounts_login);
}

/// What the panel builds from a feed row: the chip and the note of a
/// login that needs a person, none for one that does not.
#[test]
fn a_card_is_marked_only_for_a_login_that_needs_a_person() {
    use crate::cc_usage::login::{mark_card, LoginFacts};
    let now = 1_795_800_000;
    let (accounts, _, _) = accounts_data();
    let mut card = accounts[5].clone();
    mark_card(&mut card, &LoginFacts { expires_at: Some(now + 20 * 86_400), ..LoginFacts::default() }, now);
    assert_eq!((card.note.as_str(), card.status_label.as_str()), ("", accounts[5].status_label.as_str()));
    mark_card(&mut card, &LoginFacts { expires_at: Some(now - 1), ..LoginFacts::default() }, now);
    assert_eq!((card.note.as_str(), card.note_severity, card.status_severity), ("login expired, log in again", 2, 2));
    assert_eq!(card.status_label, "login");
    let mut codex = accounts[9].clone();
    mark_card(&mut codex, &LoginFacts { last_refresh: Some(now - 22 * 86_400), ..LoginFacts::default() }, now);
    assert_eq!((codex.note.as_str(), codex.note_severity), ("not renewed for 22 days", 1));
    let mut soon = accounts[0].clone();
    mark_card(&mut soon, &LoginFacts { expires_at: Some(now + 2 * 86_400), ..LoginFacts::default() }, now);
    assert!(soon.note.starts_with("log in again by ") && soon.note_severity == 1, "{}", soon.note);
    assert_eq!((soon.status_label.as_str(), soon.status_severity), (t(Msg::StatusLimit), 2), "a red limit keeps its chip");
    let mut free = accounts[1].clone();
    mark_card(&mut free, &LoginFacts { expires_at: Some(now + 2 * 86_400), ..LoginFacts::default() }, now);
    assert_eq!((free.status_label.as_str(), free.status_severity), (t(Msg::StatusLogin), 1));
}
