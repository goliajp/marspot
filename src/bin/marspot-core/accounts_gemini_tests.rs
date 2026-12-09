//! The accounts panel lists the Gemini accounts the feed has a reading
//! for, however many there are, and none while the feed has none.

use marspot_term::test_env::sandbox_state_dir;

use crate::window_state_tests::{app_with, win};
use super::*;

/// A feed of `read` accounts with a reading, then one never read.
fn feed(read: usize) -> String {
    let row = |n: usize| {
        let reset = 1_796_025_600 + n as i64 * 3_600;
        format!(
            r#"{{"name":"Gemini {n}","profile":{n},"status":"allowed","utilization_5h":null,"utilization_7d":null,"reset_5h":null,"reset_7d":null,"model_limits":[{{"label":"Pro","utilization":1,"reset":{reset},"window_minutes":1440}}],"credits":null,"tier":"","collected_at":"2026-12-09T16:25:03+00:00"}}"#
        )
    };
    let unread = r#"{"name":"Gemini 9","profile":9,"status":"unknown","utilization_5h":null,"utilization_7d":null,"reset_5h":null,"reset_7d":null,"model_limits":[],"credits":null,"tier":"","collected_at":null}"#;
    let rows: Vec<String> = (1..=read).map(row).chain([unread.to_string()]).collect();
    format!(r#"{{"version":1,"generated_at":"2026-12-09T16:25:03+00:00","accounts":[{}]}}"#, rows.join(","))
}

/// The Gemini cards of a freshly opened accounts panel, with the Gemini
/// feed as `body` (no file for `None`).
fn gemini_cards(body: Option<String>) -> Vec<marspot::ui::components::cc_usage_modal::CcUsageAccountRender> {
    let sandbox = sandbox_state_dir();
    let path = marspot::gemini_usage::own_feed_path();
    assert!(path.starts_with(sandbox.path()), "the feed is not in the test's state root");
    if let Some(body) = body {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, body).unwrap();
    }
    let mut app = app_with(&sandbox, vec![win(2, vec![Pane::new_dormant(80, 24)])]);
    app.toggle_panel(0, SurfaceKind::Accounts);
    let render = app.build_cc_usage_render(0).expect("the panel is open");
    render.accounts.into_iter().filter(|c| c.name.starts_with("Gemini")).collect()
}

#[test]
fn accounts_lists_each_gemini_account_read_and_its_window_on_the_timeline() {
    for read in [1usize, 3] {
        let cards = gemini_cards(Some(feed(read)));
        let names: Vec<String> = cards.iter().map(|c| c.name.clone()).collect();
        let want: Vec<String> = (1..=read).map(|n| format!("Gemini {n}")).collect();
        assert_eq!(names, want, "{read} read: a card for each, none for the unread row");
        for (n, c) in cards.iter().enumerate() {
            let w: Vec<(&str, Option<f32>, Option<i64>)> = c.windows.iter().map(|w| (w.label.as_str(), w.util, w.reset_unix)).collect();
            // a window with a reset is what the timeline draws a bar for
            assert_eq!(w, [("pro", Some(1.0), Some(1_796_025_600 + (n as i64 + 1) * 3_600))]);
        }
    }
}

#[test]
fn accounts_no_gemini_reading_no_gemini_card() {
    assert!(gemini_cards(None).is_empty(), "no feed");
    assert!(gemini_cards(Some(feed(0))).is_empty(), "only rows never read");
}
