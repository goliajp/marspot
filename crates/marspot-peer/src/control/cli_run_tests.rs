use super::*;

fn answer(json: &str) -> Value {
    crate::json::parse(json).unwrap()
}

/// Every form of the line: the model's own limit only where it has one,
/// `?` for each reading not taken, the stop, the batch and a move only
/// where there.
#[test]
fn run_line_names_the_account_and_its_readings() {
    let full = answer(r#"{"profile":1,"model_limit":{"label":"fable","used":3},"week_used":5,"stop_at":70}"#);
    assert_eq!(landed_line("claude-fable-5-2", &full, None), "marspot-peer: claude-fable-5-2 → P1 (fable 3%, 7d 5%, stop-at 70%)");
    assert_eq!(
        landed_line("claude-fable-5-2", &full, Some("devops-check")),
        "marspot-peer: claude-fable-5-2 → P1 (fable 3%, 7d 5%, stop-at 70%, batch devops-check)"
    );
    let no_limit = answer(r#"{"profile":2,"week_used":40,"stop_at":95}"#);
    assert_eq!(landed_line("opus", &no_limit, None), "marspot-peer: opus → P2 (7d 40%, stop-at 95%)");
    let unread = answer(r#"{"profile":3,"model_limit":{"label":"fable"}}"#);
    assert_eq!(landed_line("claude-fable-5-2", &unread, Some("b")), "marspot-peer: claude-fable-5-2 → P3 (fable ?, 7d ?, batch b)");
    let moved = answer(r#"{"profile":4,"week_used":1,"stop_at":60,"moved_from":2}"#);
    assert_eq!(
        landed_line("gpt-5.5", &moved, Some("x")),
        "marspot-peer: gpt-5.5 → P4 (7d 1%, stop-at 60%, batch x, moved from P2, which cannot take it)"
    );
}

/// A run placed past the default stop gets one more line, saying so
/// with the room left; one under it gets none.
#[test]
fn run_placed_past_the_default_stop_says_so() {
    let placement = "placed past the default stop line: no account was under it, and P9 has the most room for fable-5-2, 35.8 points of room under 95% at 23% now; it stops at 95%";
    let past = answer(&format!(r#"{{"profile":9,"stop_at":95,"placement":"{placement}"}}"#));
    assert_eq!(placement_line(&past), Some(format!("marspot-peer: {placement}")));
    assert_eq!(placement_line(&answer(r#"{"profile":1,"stop_at":70}"#)), None);
}

/// `--quiet` is a flag before `--`; after it, it is the command's.
#[test]
fn run_quiet_is_read_before_the_command_only() {
    let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let (_, command, quiet) = parse(&args(&["--agent", "claude", "--model", "m", "--quiet", "--", "true"])).unwrap();
    assert!(quiet);
    assert_eq!(command, ["true"]);
    let (_, command, quiet) = parse(&args(&["--agent", "claude", "--model", "m", "--", "echo", "--quiet"])).unwrap();
    assert!(!quiet);
    assert_eq!(command, ["echo", "--quiet"]);
}
