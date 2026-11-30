use super::*;

const K: f64 = 0.5;

fn span(to: i64, hours: f64, meter: [Option<f64>; 2], local: [f64; 2]) -> Span {
    Span { to, hours, meter, local }
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn sched_external_is_what_the_meter_moved_beyond_local_use() {
    let mut e = External::new(1e9, K);
    assert_eq!(e.rate(1), None);
    // two hours: the week moved 0.05, the window 0.04; locally 0.01 Fable and 0.02 other
    e.observe(1, span(7200, 2.0, [Some(0.05), Some(0.04)], [0.01, 0.02]));
    let r = e.rate(1).unwrap();
    // window left over 0.04 - 0.01 / 0.5 = 0.02 shares, so 0.01 weeks of Fable, 0.005 an hour
    assert!(near(r.per_h[0], 0.005), "{r:?}");
    // week left over 0.02 an hour less that Fable
    assert!(near(r.per_h[1], 0.01 - 0.005), "{r:?}");
    assert_eq!(r.hours, [2.0, 2.0]);
}

#[test]
fn sched_external_leaves_out_a_window_at_its_limit_and_weighs_recent_spans_more() {
    let mut e = External::new(1.0, K);
    e.observe(2, span(3600, 1.0, [Some(0.10), None], [0.0, 0.0]));
    let r = e.rate(2).unwrap();
    assert_eq!(r.hours, [1.0, 0.0], "the spent window says nothing");
    assert!(near(r.per_h[0], 0.0) && near(r.per_h[1], 0.10));
    // an hour later a span with nothing from outside: the old one weighs half
    e.observe(2, span(7200, 1.0, [Some(0.0), None], [0.0, 0.0]));
    let r = e.rate(2).unwrap();
    assert!(near(r.per_h[1], 0.05 / 1.5), "{r:?}");
}

#[test]
fn sched_external_shows_a_negative_estimate_as_it_is() {
    let mut e = External::new(1e9, K);
    e.observe(3, span(3600, 1.0, [Some(0.01), Some(0.0)], [0.0, 0.03]));
    let r = e.rate(3).unwrap();
    assert!(near(r.per_h[1], -0.02), "{r:?}");
}
