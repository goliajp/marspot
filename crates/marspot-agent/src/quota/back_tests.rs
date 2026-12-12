use super::super::choose::MUST_LAST_H;
use super::super::{Class, FIVE_FULL, FiveHour, KAPPA_FABLE, Quant};

fn q(r: f64, f: f64, five: Option<FiveHour>) -> Quant {
    Quant { id: 6, r, f, t: 138.0, tf: 120.0, open: false, stale: false, five }
}

/// P6 on 2026-12-12 11:25, its week at its last feed percent renewing
/// in 138 hours: shut for days for either class.  A restricted pane
/// whose window alone is spent waits for that window's renewal.
#[test]
fn quota_back_in_h_a_spent_reading_is_shut_until_it_renews() {
    let p6 = q(0.01, KAPPA_FABLE * 0.2, None);
    assert_eq!(p6.back_in_h(Class::Plain), 138.0);
    assert_eq!(p6.back_in_h(Class::Restricted), 138.0);
    let fable_out = q(0.5, KAPPA_FABLE * 0.01, None);
    assert_eq!(fable_out.back_in_h(Class::Restricted), 120.0);
    assert!(fable_out.spent_for(Class::Restricted) && !fable_out.spent_for(Class::Plain));
    // a spent five-hour window renewing later than the week counts too
    let late = Quant { t: 1.0, tf: 1.0, ..q(0.0, 0.0, Some(FiveHour { left: 0.0, renews_h: 3.0, full: FIVE_FULL })) };
    assert_eq!(late.back_in_h(Class::Plain), 3.0);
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
        assert_eq!(unread.back_in_h(class), 0.0);
        assert!(!unread.spent_for(class));
    }
    let five = q(0.5, KAPPA_FABLE * 0.5, Some(FiveHour { left: 0.1, renews_h: 2.5, full: FIVE_FULL }));
    assert_eq!(five.back_in_h(Class::Restricted), 2.5);
    let passed = q(0.5, KAPPA_FABLE * 0.5, Some(FiveHour { left: 0.1, renews_h: -1.0, full: FIVE_FULL }));
    assert_eq!(passed.back_in_h(Class::Plain), 0.0);
    for x in [unread, five, passed] {
        assert!(x.back_in_h(Class::Restricted) <= MUST_LAST_H);
    }
}
