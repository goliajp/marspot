//! The usage-limit panel's close never picks the paid option.

use super::super::limit_panels::{esc_closes, recorded, run_close};
use crate::plugins::claudecode::limit_panel::panel;

/// The panel a refused pane sits at before its move (pane 479,
/// 2026-12-12): whatever the cursor is on and however claude redraws
/// after Esc, the close never chooses "Switch to usage credits".  No
/// key that picks an option by number or moves the cursor goes in, and
/// Enter goes in only while the cursor is on the stop option.
#[test]
fn the_close_never_chooses_usage_credits() {
    // claude after a key: Esc ignored, Esc closing, Esc moving the cursor to credits
    type Redraw = fn(&[u8], &str) -> Option<String>;
    let ignores: Redraw = |k, s| (k == b"\x1b").then(|| s.to_string());
    let to_credits: Redraw = |k, _| (k == b"\x1b").then(|| recorded(3));
    for cursor in 1..=3 {
        for redraw in [ignores, esc_closes, to_credits] {
            let mut on_credits = Vec::new();
            let r = run_close(&recorded(cursor), |k, s| {
                if k == b"\r" && panel(s).is_some_and(|p| p.cursor == Some(3)) {
                    on_credits.push(s.to_string());
                }
                redraw(k, s)
            });
            assert!(on_credits.is_empty(), "Enter on the credits option, cursor {cursor}");
            for k in &r.keys {
                assert!(k.as_slice() == b"\x1b" || k.as_slice() == b"\r", "cursor {cursor}: key {k:?} sent");
            }
        }
    }
}
