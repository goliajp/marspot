use super::*;
use crate::quota::KAPPA_FABLE;

const NOW: i64 = 1_795_000_000;

fn room(week: f64, fable: Option<f64>, status: &str, age_s: i64) -> Room {
    Room::Known {
        status: status.into(),
        util_5h: Some(0.1),
        util_7d: Some(week),
        reset_7d: NOW + 86_400,
        models: fable.map(|f| vec![("fable".to_string(), Some(f))]).unwrap_or_default(),
        models_measured_at: NOW - age_s,
        measured_at: NOW - age_s,
    }
}

fn fable_ask(stop_at: Option<f64>) -> Ask<'static> {
    Ask { model: Some("fable-5-2"), kappa: KAPPA_FABLE, rate: 0.01, hours: 0.5, stop_at }
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// Fable's usable amount is the smaller of half what its cap has left
/// and what the week has left.
#[test]
fn allowance_fable_is_half_its_cap_bounded_by_the_week() {
    let (l, full) = left(&room(0.7, Some(0.6), "allowed", 60), Some("fable-5-2"), KAPPA_FABLE).unwrap();
    assert!(near(l, 0.2) && near(full, 0.5), "{l} {full}");
    let (l, _) = left(&room(0.7, Some(0.2), "allowed", 60), Some("fable-5-2"), KAPPA_FABLE).unwrap();
    assert!(near(l, 0.3), "the week binds: {l}");
    assert!(near(reading(&room(0.7, Some(0.2), "allowed", 60), Some("fable-5-2"), KAPPA_FABLE).unwrap(), 0.4));
    // a model with no cap of its own reads the week
    assert!(near(reading(&room(0.7, Some(0.2), "allowed", 60), Some("opus-5-5"), KAPPA_FABLE).unwrap(), 0.7));
    // a cap the feed lists without a number is not read
    let mut unread = room(0.1, Some(0.0), "allowed", 60);
    if let Room::Known { models, .. } = &mut unread {
        models[0].1 = None;
    }
    assert_eq!(judge(&unread, &Around::default(), &fable_ask(None), NOW), Err(Out::Unread));
}

/// Rejected, paying, spent and old readings are never picked.
#[test]
fn allowance_refused_paying_and_stale_accounts_are_out() {
    let around = Around { week_h: 100.0, cap_h: 100.0, ..Around::default() };
    let ask = fable_ask(None);
    assert_eq!(judge(&room(0.2, Some(0.1), "rejected", 60), &around, &ask, NOW), Err(Out::Refused("rejected".into())));
    assert_eq!(judge(&room(0.2, Some(0.1), "paying", 60), &around, &ask, NOW), Err(Out::Refused("paying".into())));
    assert_eq!(judge(&room(0.2, Some(1.0), "allowed", 60), &around, &ask, NOW), Err(Out::Refused("spent".into())));
    assert_eq!(judge(&room(0.2, Some(0.1), "allowed", 16 * 60), &around, &ask, NOW), Err(Out::Stale(16 * 60)));
    assert_eq!(judge(&Room::Unknown, &around, &ask, NOW), Err(Out::Unread));
    let fit = judge(&room(0.2, Some(0.1), "allowed", 14 * 60), &around, &ask, NOW).unwrap();
    assert!(near(fit.left, 0.45) && near(fit.reading, 0.1) && near(fit.stop_at, STOP_MOST), "{fit:?}");
}

/// What the panes already on an account are expected to use while the
/// work runs is taken off first; the work goes only where enough is
/// left after that.
#[test]
fn allowance_the_panes_on_an_account_are_served_first() {
    let r = room(0.3, Some(0.5), "allowed", 60); // 0.225 to the stop
    let idle = Around { week_h: 100.0, cap_h: 100.0, ..Around::default() };
    let ask = Ask { stop_at: Some(0.95), ..fable_ask(None) };
    assert!(judge(&r, &idle, &ask, NOW).is_ok());
    let busy = Around { load: Load { restricted: 0.446, plain: 0.0 }, ..idle };
    match judge(&r, &busy, &ask, NOW) {
        Err(Out::Short { left, need }) => assert!(near(left, 0.002) && near(need, 0.005), "{left} {need}"),
        other => panic!("{other:?}"),
    }
}

/// The default stop leaves the account's panes what they use until the
/// window renews, never above 95% or below 50%; an asked stop above 95%
/// is held at 95%, and an account at its stop takes nothing.
#[test]
fn allowance_stop_defaults_to_what_the_panes_need() {
    let idle = Around { week_h: 50.0, cap_h: 50.0, ..Around::default() };
    assert!(near(default_stop(&idle, true, KAPPA_FABLE), STOP_MOST));
    let some = Around { load: Load { restricted: 0.002, plain: 0.0 }, ..idle };
    assert!(near(default_stop(&some, true, KAPPA_FABLE), 0.8), "{}", default_stop(&some, true, KAPPA_FABLE));
    let heavy = Around { load: Load { restricted: 0.02, plain: 0.0 }, ..idle };
    assert!(near(default_stop(&heavy, true, KAPPA_FABLE), STOP_LEAST));
    let plain = Around { load: Load { restricted: 0.0, plain: 0.001 }, ..idle };
    assert!(near(default_stop(&plain, false, 1.0), 0.95));

    let r = room(0.3, Some(0.85), "allowed", 60);
    match judge(&r, &some, &fable_ask(None), NOW) {
        Err(Out::AtStop { reading, stop_at }) => assert!(near(reading, 0.85) && near(stop_at, 0.8), "{reading} {stop_at}"),
        other => panic!("{other:?}"),
    }
    let asked = judge(&room(0.3, Some(0.5), "allowed", 60), &idle, &fable_ask(Some(1.0)), NOW).unwrap();
    assert!(near(asked.stop_at, STOP_MOST));
    let out = Out::AtStop { reading: 0.85, stop_at: 0.8 }.why("claude-fable-5-2");
    assert_eq!(out, "claude-fable-5-2 is at 85%, its stop is 80%");
}

/// Work of a known length held on an account reserves what it uses in
/// all, however far off the window's renewal is; a pane's load there
/// reserves its use until then.
#[test]
fn allowance_held_work_reserves_its_own_length_not_the_window() {
    let load = Load { restricted: 0.0, plain: 0.0067 };
    let as_pane = Around { load, week_h: 39.0, cap_h: 39.0, ..Around::default() };
    assert!(near(default_stop(&as_pane, false, 1.0), 1.0 - 0.0067 * 39.0), "{}", default_stop(&as_pane, false, 1.0));
    let held = Around { held: Load { restricted: 0.0, plain: 0.0067 * 0.5 }, week_h: 39.0, cap_h: 39.0, ..Around::default() };
    assert!(near(default_stop(&held, false, 1.0), STOP_MOST), "{}", default_stop(&held, false, 1.0));
    let r = room(0.91, None, "allowed", 60);
    let ask = Ask { model: None, kappa: 1.0, rate: 0.0067, hours: 0.5, stop_at: None };
    assert!(matches!(judge(&r, &as_pane, &ask, NOW), Err(Out::AtStop { .. })));
    let fit = judge(&r, &held, &ask, NOW).unwrap();
    // the stop clamped at STOP_MOST leaves the held work room above it: only the ask comes off
    assert!(near(fit.spare, (0.95 - 0.91) - 0.0067 * 0.5), "{fit:?}");
}

/// Under a default stop that held work moved without reaching a bound,
/// the held work's use is already above the stop: it is taken off what
/// the account has once, not again from the room under the stop.
#[test]
fn allowance_held_work_under_an_unclamped_stop_counts_once() {
    let held = Around { held: Load { restricted: 0.0, plain: 0.1 }, week_h: 39.0, cap_h: 39.0, ..Around::default() };
    assert!(near(default_stop(&held, false, 1.0), 0.9), "{}", default_stop(&held, false, 1.0));
    let ask = Ask { model: None, kappa: 1.0, rate: 0.01, hours: 0.5, stop_at: None };
    let fit = judge(&room(0.85, None, "allowed", 60), &held, &ask, NOW).unwrap();
    assert!(near(fit.spare, 0.05 - 0.005), "{fit:?}");
    // an asked stop keeps nothing above it: the held work's use comes off the room under it
    let asked = Ask { stop_at: Some(0.9), ..ask };
    assert!(matches!(judge(&room(0.85, None, "allowed", 60), &held, &asked, NOW), Err(Out::Short { .. })));
}

/// A default stop clamped at STOP_MOST leaves more above it than the held
/// work needs, so none of it comes off the room under it, and the room
/// does not jump where the clamp lets go; clamped at STOP_LEAST, only what
/// does not fit above the stop comes off.
#[test]
fn allowance_held_work_under_a_clamped_stop_counts_what_the_stop_leaves_out() {
    let ask = Ask { model: None, kappa: 1.0, rate: 0.001, hours: 1.0, stop_at: None };
    let spare = |held: f64, reading: f64| {
        let around = Around { held: Load { restricted: 0.0, plain: held }, week_h: 39.0, cap_h: 39.0, ..Around::default() };
        judge(&room(reading, None, "allowed", 60), &around, &ask, NOW).map(|f| f.spare)
    };
    // unclamped 0.951 is held at 0.95, which leaves 0.05 above it, more than 0.049
    assert!(spare(0.049, 0.5).is_ok_and(|s| near(s, 0.45 - 0.001)), "{:?}", spare(0.049, 0.5));
    assert!(spare(0.05, 0.5).is_ok_and(|s| near(s, 0.45 - 0.001)), "{:?}", spare(0.05, 0.5));
    // unclamped 0.4 is held at 0.5: 0.5 of the 0.6 held fits above it, 0.1 comes off
    assert!(spare(0.6, 0.2).is_ok_and(|s| near(s, 0.3 - 0.1 - 0.001)), "{:?}", spare(0.6, 0.2));
}
