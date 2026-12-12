use super::super::choose::MUST_LAST_H;
use super::super::{Class, FIVE_FULL, FiveHour, KAPPA_FABLE, Quant};

const K: Option<f64> = Some(KAPPA_FABLE);

fn q(r: f64, f: f64, five: Option<FiveHour>) -> Quant {
    Quant { id: 6, r, f, t: 138.0, tf: 120.0, open: false, stale: false, window_unread: false, five }
}

/// P6 on 2026-12-12 11:25, its week at its last feed percent renewing
/// in 138 hours: shut for days for either class.  A restricted pane
/// whose window alone is spent waits for that window's renewal.
#[test]
fn quota_back_in_h_a_spent_reading_is_shut_until_it_renews() {
    let p6 = q(0.01, KAPPA_FABLE * 0.2, None);
    assert_eq!(p6.back_in_h(Class::Plain, K), 138.0);
    assert_eq!(p6.back_in_h(Class::Restricted, K), 138.0);
    let fable_out = q(0.5, KAPPA_FABLE * 0.01, None);
    assert_eq!(fable_out.back_in_h(Class::Restricted, K), 120.0);
    assert!(fable_out.at_last(Class::Restricted, K) && !fable_out.at_last(Class::Plain, K));
    // a spent five-hour window renewing later than the week counts too
    let late = Quant { t: 1.0, tf: 1.0, ..q(0.0, 0.0, Some(FiveHour { left: 0.0, renews_h: 3.0, full: FIVE_FULL })) };
    assert_eq!(late.back_in_h(Class::Plain, K), 3.0);
}

/// A refusal no reading explains (the feed says `rejected` at half the
/// week, its five-hour use unread or stale) may be a short one: it never
/// counts as shut for days.  With a five-hour window read, the account
/// is back when that renews; with none, at once, and the pane waits for
/// it as before.
#[test]
fn quota_back_in_h_an_unexplained_refusal_is_not_shut_for_days() {
    let unread = q(0.5, KAPPA_FABLE * 0.5, None);
    for class in [Class::Plain, Class::Restricted] {
        assert_eq!(unread.back_in_h(class, K), 0.0);
        assert!(!unread.at_last(class, K));
    }
    let five = q(0.5, KAPPA_FABLE * 0.5, Some(FiveHour { left: 0.1, renews_h: 2.5, full: FIVE_FULL }));
    assert_eq!(five.back_in_h(Class::Restricted, K), 2.5);
    let passed = q(0.5, KAPPA_FABLE * 0.5, Some(FiveHour { left: 0.1, renews_h: -1.0, full: FIVE_FULL }));
    assert_eq!(passed.back_in_h(Class::Plain, K), 0.0);
    for x in [unread, five, passed] {
        assert!(x.back_in_h(Class::Restricted, K) <= MUST_LAST_H);
    }
}

/// A restricted window listed with no reading reads `f` 0, which is no
/// sign it is spent: a refusal at half the week is the unexplained one,
/// back when a read five-hour window renews, else at once, for either
/// class, and the account is not spent for a restricted pane.
#[test]
fn quota_back_in_h_an_unread_window_is_not_spent() {
    let unread = Quant { window_unread: true, ..q(0.5, 0.0, None) };
    for class in [Class::Plain, Class::Restricted] {
        assert_eq!(unread.back_in_h(class, K), 0.0);
        assert!(!unread.at_last(class, K));
    }
    let five = Quant { window_unread: true, ..q(0.5, 0.0, Some(FiveHour { left: 0.0, renews_h: 2.5, full: FIVE_FULL })) };
    assert_eq!(five.back_in_h(Class::Restricted, K), 2.5);
    // read, the same zero is a spent window
    assert_eq!(q(0.5, 0.0, None).back_in_h(Class::Restricted, K), 120.0);
    // a spent week still shuts it for days
    assert_eq!(Quant { window_unread: true, ..q(0.01, 0.0, None) }.back_in_h(Class::Restricted, K), 138.0);
}

/// `f` is read in weeks of a window `kappa` weeks full, so its last
/// percent is `kappa` of a feed step: a window holding 0.8% of a week
/// with half a week full reads 98%, not its last percent; with the
/// size unknown (`f` then reads in whole weeks) it is.
#[test]
fn quota_at_last_scales_the_window_by_its_size() {
    let mid = q(0.5, 0.008, None);
    assert!(!mid.at_last(Class::Restricted, Some(0.5)) && mid.at_last(Class::Restricted, None));
    assert_eq!(mid.back_in_h(Class::Restricted, Some(0.5)), 0.0);
    assert_eq!(mid.back_in_h(Class::Restricted, None), 120.0);
    let last = q(0.5, 0.004, None);
    for kappa in [Some(0.5), None] {
        assert!(last.at_last(Class::Restricted, kappa) && !last.at_last(Class::Plain, kappa));
        assert_eq!(last.back_in_h(Class::Restricted, kappa), 120.0);
    }
}

/// A window listed unread reads `f` 0 and is not at its last percent;
/// read, the same 0 is.  An unread window is also not taken by a
/// restricted pane (`accepts`), so the choices that drop accounts at
/// their last percent from accounts that take the pane never weigh it.
#[test]
fn quota_at_last_an_unread_window_is_no_reading() {
    let unread = Quant { window_unread: true, ..q(0.5, 0.0, None) };
    let read = q(0.5, 0.0, None);
    for kappa in [K, None] {
        assert!(!unread.at_last(Class::Restricted, kappa) && read.at_last(Class::Restricted, kappa));
    }
    let open = Quant { open: true, ..unread };
    assert!(!open.accepts(Class::Restricted) && open.accepts(Class::Plain));
}
