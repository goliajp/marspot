//! The accounts panel's cards, made from the feeds: every Claude
//! account, then every Codex, Kimi and Gemini one, each with the windows it is
//! metered on.

use crate::agent_resets::ResetLine;
use crate::cc_usage::{self, CcStatusKind, CcUsage, CcWindow, CodexUsage};
use crate::ui::components::cc_usage_modal::{CcUsageAccountRender, CcUsageWindowRender};
use crate::ui::strings::{self, Arg, MonthDayTime};

/// The agents whose stored resets a card of each feed lists.
pub const CLAUDE_AGENTS: &[&str] = &["claude"];
pub const CODEX_AGENTS: &[&str] = &["codex", "kimi", "gemini"];

/// `unix` as the panel writes a date and time, in the machine's zone.
pub fn month_day_time(unix: i64) -> MonthDayTime {
    let (month, day, hour, minute) = cc_usage::local_mdhm(unix);
    MonthDayTime { month, day, hour, minute }
}

/// A window as a card's bar and a timeline bar.  Windows carry their
/// own reset, so the bar-end label is formatted per window.
fn window(w: &CcWindow) -> CcUsageWindowRender {
    CcUsageWindowRender {
        label: w.label.clone(),
        util: w.util.map(|u| u as f32),
        reset_unix: w.reset,
        span_secs: Some(w.span_secs),
        reset_hm: w.reset.map(|at| {
            let (_, _, h, mi) = cc_usage::local_mdhm(at);
            format!("{h:02}:{mi:02}")
        }).unwrap_or_default(),
    }
}

/// One card.  Its footer names one reset, and the useful one is the
/// window that turns over first: that is when the account can be used
/// again.
fn card(name: &str, email: &str, status: &str, ws: &[CcWindow], resets: Vec<ResetLine>) -> CcUsageAccountRender {
    let kind = CcStatusKind::classify(status);
    CcUsageAccountRender {
        name: name.to_string(),
        email: email.to_string(),
        status_label: kind.label(status),
        status_severity: match kind {
            CcStatusKind::Ok => 0,
            CcStatusKind::Warn => 1,
            _ => 2,
        },
        reset_label: ws.iter().filter_map(|w| w.reset).min().map_or_else(String::new, |at| strings::text(Arg::ResetAt(month_day_time(at)))),
        note: String::new(),
        note_severity: 0,
        windows: ws.iter().map(window).collect(),
        resets,
    }
}

/// Every account of the two feeds as a card, Claude first.  `resets`
/// gives the stored-reset lines of the account named so among those
/// agents, metered on those windows.
pub fn account_cards(
    claude: Option<&CcUsage>,
    codex: Option<&CodexUsage>,
    now_unix: i64,
    mut resets: impl FnMut(&[&str], &str, &[CcWindow]) -> Vec<ResetLine>,
) -> Vec<CcUsageAccountRender> {
    let mut cards = Vec::new();
    for a in claude.iter().flat_map(|d| d.accounts.iter()) {
        let ws = a.windows();
        let lines = resets(CLAUDE_AGENTS, &a.name, &ws);
        let mut c = card(&a.name, &a.email, &a.status, &ws, lines);
        cc_usage::login::mark_card(&mut c, &a.login, now_unix);
        cards.push(c);
    }
    for a in codex.iter().flat_map(|d| d.accounts.iter()) {
        let lines = resets(CODEX_AGENTS, &a.name, &a.windows);
        let mut c = card(&a.name, &a.email, &a.status, &a.windows, lines);
        cc_usage::login::mark_card(&mut c, &a.login, now_unix);
        cards.push(c);
    }
    cards
}
