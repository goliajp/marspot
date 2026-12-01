use super::*;

fn sample() -> PaneCountdown {
    PaneCountdown { started_ms: 1_700_000_000_123, secs: 5, latest_ms: 1_700_000_060_123, row: "A1".into(), from: "P6".into(), to: "P9".into() }
}

#[test]
fn a_countdown_and_its_end_cancel_and_shown_round_trip() {
    let c = sample();
    assert_eq!(decode_pane_countdown(&encode_pane_countdown(42, &c)).unwrap(), (42, c.clone()));
    assert_eq!(c.ends_ms(), c.started_ms + 5000);
    for end in [CountdownEnd::Done, CountdownEnd::Cancelled, CountdownEnd::Withdrawn] {
        assert_eq!(decode_pane_countdown_end(&encode_pane_countdown_end(7, end)).unwrap(), (7, end));
    }
    for by in [CancelBy::Key, CancelBy::Click] {
        assert_eq!(decode_countdown_cancel(&encode_countdown_cancel(7, by)).unwrap(), (7, by));
    }
    assert_eq!(decode_countdown_shown(&encode_countdown_shown(7, 99)).unwrap(), (7, 99));
}

#[test]
fn short_payloads_are_refused_and_a_later_builds_tail_is_skipped() {
    let full = encode_pane_countdown(1, &sample());
    for cut in [0, 7, 15, 24, 25, full.len() - 1] {
        assert!(decode_pane_countdown(&full[..cut]).is_err(), "cut at {cut}");
    }
    let mut later = full.clone();
    later.extend_from_slice(b"a later build's tail");
    assert_eq!(decode_pane_countdown(&later).unwrap().1, sample());
    let mut over = full.clone();
    over[25] = (COUNTDOWN_MAX_TEXT + 1) as u8;
    assert!(decode_pane_countdown(&over).is_err(), "a text past its cap");
    assert!(decode_pane_countdown_end(&[0; 8]).is_err());
    assert_eq!(decode_pane_countdown_end(&[1, 0, 0, 0, 0, 0, 0, 0, 9]).unwrap().1, CountdownEnd::Withdrawn);
    assert!(decode_countdown_cancel(&[0; 8]).is_err());
    assert!(decode_countdown_shown(&[0; 15]).is_err());
}

#[test]
fn long_text_is_cut_on_a_character() {
    let mut c = sample();
    c.to = "設".repeat(40);
    let (_, back) = decode_pane_countdown(&encode_pane_countdown(3, &c)).unwrap();
    assert!(back.to.len() <= COUNTDOWN_MAX_TEXT && c.to.starts_with(&back.to) && !back.to.is_empty());
}
