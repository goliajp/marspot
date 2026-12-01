use super::*;
use crate::shell_proto::BusyStep;

fn restore() -> PaneBusy {
    let step = |kind, arg: &str| BusyStep { kind, arg: arg.into() };
    PaneBusy {
        verb: BusyVerb::Restoring,
        why: BusyWhy::MachineRestarted,
        why_a: String::new(),
        why_b: String::new(),
        agent: "claude".into(),
        model: "fable5.2".into(),
        dir: "/home/u/work/devops".into(),
        steps: vec![
            step(BusyStepKind::StartShell, "/home/u/work/devops"),
            step(BusyStepKind::ApplyLaunchArgs, ""),
            step(BusyStepKind::ResumeConversation, "7febb16d"),
        ],
        current: 1,
        started_ms: 1_000_000,
        bound_ms: 60_000,
    }
}

/// The text without the role characters.
fn plain(text: &str) -> Vec<String> {
    text.lines().map(|l| l.chars().skip(1).collect()).collect()
}

#[test]
fn a_running_card_says_what_which_pane_why_and_where_it_is() {
    let text = card_text(&CardState::Busy(&restore()), "devops #5528", "/home/u", 1_012_400);
    assert_eq!(
        plain(&text),
        [
            "Restoring…  12s",
            "devops #5528 · claude · fable5.2 · ~/work/devops",
            "after the machine restarted",
            "✓ start shell in ~/work/devops",
            "▸ apply launch args",
            "· resume conversation 7febb16d…",
            "input to this pane is off until this finishes",
        ]
    );
}

#[test]
fn the_elapsed_time_moves_only_with_whole_seconds() {
    let b = restore();
    let at = |ms| card_text(&CardState::Busy(&b), "p", "", ms);
    assert_eq!(at(1_012_000), at(1_012_999), "the same second draws the same card");
    assert_ne!(at(1_012_999), at(1_013_000));
    assert!(plain(&at(1_065_000))[0].ends_with("1m 05s"));
    assert!(plain(&at(0))[0].ends_with(" 0s"), "a clock behind the start reads as nothing elapsed");
}

#[test]
fn a_failed_card_names_the_step_and_the_reason_and_says_input_is_back() {
    let b = restore();
    let f = PaneFree { end: BusyEnd::TimedOut, step: 2, detail: "drew nothing in 20 s".into() };
    let lines = plain(&card_text(&CardState::Failed(Some(&b), &f), "devops #5528", "/home/u", 0));
    assert_eq!(lines[0], "Restoring…");
    assert_eq!(lines[2], "failed at “resume conversation 7febb16d…”: timed out (drew nothing in 20 s)");
    assert_eq!(lines.last().map(String::as_str), Some("input unlocked"));
    let unknown = PaneFree { end: BusyEnd::OverBound, step: 0, detail: String::new() };
    let lines = plain(&card_text(&CardState::Failed(None, &unknown), "p", "", 0));
    assert_eq!(lines, ["Working…", "p", "took longer than its limit", "input unlocked"]);
}

#[test]
fn home_is_written_as_a_tilde_and_only_a_whole_directory_is() {
    assert_eq!(tilde("/home/u/x", "/home/u"), "~/x");
    assert_eq!(tilde("/home/u", "/home/u"), "~");
    assert_eq!(tilde("/home/user2/x", "/home/u"), "/home/user2/x");
    assert_eq!(tilde("/x", ""), "/x");
}

#[test]
fn the_card_is_centred_in_its_pane_and_scales_with_the_cell() {
    let text = card_text(&CardState::Busy(&restore()), "devops #5528", "/home/u", 1_000_000);
    for scale in [1.0f32, 2.0] {
        let cell = (8.0 * scale, 16.0 * scale);
        let inner = (100.0 * scale, 40.0 * scale);
        let l = layout(&text, inner, (100, 40), cell).expect("room");
        let (pane_w, pane_h) = (100.0 * cell.0 as f64, 40.0 * cell.1 as f64);
        let left = l.card.x - inner.0 as f64;
        let right = inner.0 as f64 + pane_w - (l.card.x + l.card.w);
        let top = l.card.y_top - inner.1 as f64;
        let bottom = inner.1 as f64 + pane_h - (l.card.y_top + l.card.h);
        assert!((left - right).abs() <= 2.0 * scale as f64, "{scale}x: {left} vs {right}");
        assert!((top - bottom).abs() <= 2.0 * scale as f64, "{scale}x: {top} vs {bottom}");
        assert_eq!(l.lines.len(), 7);
        assert!(l.card.h >= 7.0 * cell.1 as f64, "{scale}x: every line fits");
    }
    assert!(layout(&text, (0.0, 0.0), (10, 40), (8.0, 16.0)).is_none(), "a pane too narrow holds none");
}

#[test]
fn a_narrow_pane_wraps_the_card_and_keeps_each_lines_role() {
    let text = card_text(&CardState::Busy(&restore()), "devops #5528", "/home/u", 1_000_000);
    let l = layout(&text, (0.0, 0.0), (24, 40), (8.0, 16.0)).expect("room");
    assert!(l.lines.len() > 7, "long lines broke");
    assert!(l.lines.iter().all(|(_, s)| width(s) <= 20));
    assert_eq!(l.lines[0].0, Role::Head);
    assert_eq!(l.lines.last().map(|(r, _)| *r), Some(Role::Foot));
    assert!(l.lines.iter().any(|(r, s)| *r == Role::Now && s.starts_with('▸')));
}
