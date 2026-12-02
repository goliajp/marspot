use super::super::super::quota::Refusal;
use super::*;

const NOW: i64 = 1_796_000_000;

/// The status the collector writes: `rejected` when any window is full.
fn room(u5: Option<f64>, u7: f64, fable: Option<f64>) -> Room {
    let full = u5.is_some_and(|u| u >= 1.0 - 0.02) || u7 >= 1.0 || fable.is_some_and(|u| u >= 1.0);
    Room::Known {
        status: if full { "rejected" } else { "allowed" }.into(),
        util_5h: u5,
        util_7d: Some(u7),
        reset_7d: NOW + 3 * 86_400,
        models: fable.map(|u| vec![("fable".to_string(), Some(u))]).unwrap_or_default(),
        models_measured_at: NOW - 60,
        measured_at: NOW - 60,
    }
}

fn shut<'a>(rooms: &'a [(u8, Room)], model: Option<&'a str>, renews_at: i64) -> Shut<'a> {
    Shut { rooms, from: 1, model, pane: None, renews_at }
}

fn refused(seen: &mut Seen, at: i64, window: Window) {
    seen.note(1, &Refusal { at, model: String::new(), logged_out: false, window });
}

#[test]
fn refused_five_the_window_alone_waits_until_its_renewal() {
    let rooms = [(1, room(Some(0.99), 0.4, Some(0.3)))];
    let seen = Seen::default();
    assert_eq!(wait_h(&shut(&rooms, None, NOW + 5400), &seen, NOW), Some(1.5));
    assert_eq!(wait_h(&shut(&rooms, Some("fable-5"), NOW + 5400), &seen, NOW), Some(1.5));
    // no end read: none known to wait for
    assert_eq!(wait_h(&shut(&rooms, None, 0), &seen, NOW), None);
    // the window's own refusal gives the end: five hours after it
    let mut seen = Seen::default();
    refused(&mut seen, NOW - 3600, Window::FiveHour);
    assert_eq!(wait_h(&shut(&rooms, None, 0), &seen, NOW), Some(4.0));
}

#[test]
fn refused_five_another_limit_moves_the_pane() {
    let seen = Seen::default();
    // the week is spent too
    let rooms = [(1, room(Some(0.99), 1.0, None))];
    assert_eq!(wait_h(&shut(&rooms, None, NOW + 600), &seen, NOW), None);
    // Fable is spent for a Fable pane; another model's pane waits
    let rooms = [(1, room(Some(0.99), 0.4, Some(1.0)))];
    assert_eq!(wait_h(&shut(&rooms, Some("fable-5"), NOW + 600), &seen, NOW), None);
    assert!(wait_h(&shut(&rooms, Some("opus-5-5"), NOW + 600), &seen, NOW).is_some());
    // the account refused on its week this week
    let mut seen = Seen::default();
    refused(&mut seen, NOW - 60, Window::Week);
    let rooms = [(1, room(Some(0.99), 0.4, None))];
    assert_eq!(wait_h(&shut(&rooms, None, NOW + 600), &seen, NOW), None);
    // no five-hour reading and no five-hour refusal: not the window's doing
    let rooms = [(1, room(None, 0.4, None))];
    assert_eq!(wait_h(&shut(&rooms, None, NOW + 600), &Seen::default(), NOW), None);
    // the pane's own refusal names the window
    let s = Shut { pane: Some(Window::FiveHour), ..shut(&rooms, None, NOW + 600) };
    assert!(wait_h(&s, &Seen::default(), NOW).is_some());
}

#[test]
fn refused_five_an_end_read_past_five_hours_waits_five_hours_at_most() {
    let rooms = [(1, room(Some(0.99), 0.4, None))];
    assert_eq!(wait_h(&shut(&rooms, None, NOW + 10 * 3600), &Seen::default(), NOW), Some(5.0));
}

#[test]
fn refused_five_a_pane_the_view_holds_no_rate_for_moves() {
    let mut view = View::for_click(NOW, Vec::new(), None);
    assert!(!waits(&view, 5, Class::Plain, 0.01), "no rate: the move rule");
    view.panes.push((5, 1, Class::Plain, 0.0, false));
    assert!(waits(&view, 5, Class::Plain, 0.01), "a known idle pane loses nothing by waiting");
    view.panes[0].3 = 1.0;
    assert!(!waits(&view, 5, Class::Plain, 3.0), "a busy one loses more than a switch");
}
