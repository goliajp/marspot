use super::*;

fn sample() -> PaneBusy {
    PaneBusy {
        verb: BusyVerb::SwitchingAccount,
        why: BusyWhy::AccountOut,
        why_a: "P3".into(),
        why_b: "P2".into(),
        agent: "claude".into(),
        model: "fable5.2".into(),
        dir: "/home/u/proj".into(),
        steps: vec![
            BusyStep { kind: BusyStepKind::NoticeSent, arg: String::new() },
            BusyStep { kind: BusyStepKind::QuitAgent, arg: "claude".into() },
            BusyStep { kind: BusyStepKind::StartOn, arg: "P2".into() },
            BusyStep { kind: BusyStepKind::ResumeConversation, arg: "7febb16d".into() },
        ],
        current: 1,
        started_ms: 1_700_000_000_123,
        bound_ms: 90_000,
    }
}

#[test]
fn a_busy_card_round_trips() {
    let b = sample();
    assert_eq!(decode_pane_busy(&encode_pane_busy(42, &b)).unwrap(), (42, b));
}

#[test]
fn a_free_round_trips_with_and_without_a_failure() {
    let ok = PaneFree { end: BusyEnd::Done, step: 0, detail: String::new() };
    assert_eq!(decode_pane_free(&encode_pane_free(9, &ok)).unwrap(), (9, ok));
    let failed = PaneFree { end: BusyEnd::TimedOut, step: 2, detail: "drew nothing in 20 s".into() };
    assert_eq!(decode_pane_free(&encode_pane_free(9, &failed)).unwrap(), (9, failed));
}

#[test]
fn short_oversized_and_unknown_payloads_are_handled() {
    let full = encode_pane_busy(1, &sample());
    for cut in [0, 7, 12, 25, full.len() - 1] {
        assert!(decode_pane_busy(&full[..cut]).is_err(), "cut at {cut}");
    }
    let mut many = full.clone();
    many[11] = (BUSY_MAX_STEPS + 1) as u8;
    assert!(decode_pane_busy(&many).is_err(), "more steps than a card holds");
    let mut later = full.clone();
    later[8] = 200;
    later[9] = 200;
    later.extend_from_slice(b"a later build's tail");
    let (_, b) = decode_pane_busy(&later).unwrap();
    assert_eq!((b.verb, b.why), (BusyVerb::Working, BusyWhy::None), "a later build's codes read as the plain ones");
    assert!(decode_pane_free(&[1, 0, 0, 0, 0, 0, 0, 0, 1]).is_err());
}

#[test]
fn long_text_is_cut_on_a_character_and_steps_past_the_cap_are_left_out() {
    let mut b = sample();
    b.dir = "設".repeat(200);
    b.steps = (0..20).map(|i| BusyStep { kind: BusyStepKind::Label, arg: format!("s{i}") }).collect();
    let (_, back) = decode_pane_busy(&encode_pane_busy(3, &b)).unwrap();
    assert!(back.dir.len() <= BUSY_MAX_TEXT && b.dir.starts_with(&back.dir) && !back.dir.is_empty());
    assert_eq!(back.steps.len(), BUSY_MAX_STEPS);
}
