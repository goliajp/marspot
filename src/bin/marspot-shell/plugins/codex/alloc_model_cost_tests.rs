use super::*;

const WEEK: i64 = 2_000_000;

fn seen(at: i64, profile: u8, used: f64, tokens: Option<CxTokens>) -> Seen {
    Seen { at, sid: 1, profile, class: "plain", week: Some((used, WEEK)), balance: None, cap: None, tokens }
}

/// Output tokens worth `dollars` at the reference weights.
fn out(dollars: f64) -> Option<CxTokens> {
    Some(CxTokens { input: 0, cached: 0, output: (dollars * 1e6 / 50.0).round() as u64 })
}

fn span(points: f64, cost: &[(&str, f64)]) -> Span {
    Span { points, cost: cost.iter().map(|(m, d)| (m.to_string(), *d)).collect() }
}

#[test]
fn codex_cost_fits_each_model_from_spans_they_share() {
    // a costs 0.06 points per dollar, b 0.01; most spans run both
    let (a, b) = (0.06, 0.01);
    let mut spans = Vec::new();
    for k in 0..12 {
        let (da, db) = (40.0 + 40.0 * k as f64, 400.0 - 5.0 * k as f64);
        spans.push(span(a * da + b * db, &[("a", da), ("b", db)]));
    }
    let fits = fit(&spans);
    let got = |m: &str| fits.iter().find(|f| f.model == m).unwrap().clone();
    assert!((got("a").fitted.unwrap() - a).abs() < 1e-9, "{fits:?}");
    assert!((got("b").fitted.unwrap() - b).abs() < 1e-9, "{fits:?}");
    // b made at least half the cost of the first nine spans, a of the last four
    assert_eq!((got("a").led, got("b").led), (4, 9));
    assert_eq!(got("a").measured(), None, "four spans led are too few");
    assert_eq!(got("b").measured(), Some(got("b").fitted.unwrap()));
}

#[test]
fn codex_cost_a_new_model_costs_the_default_until_measured() {
    let tmp = marspot_term::test_env::TempDir::new("codex-model-cost-new");
    let dir = tmp.join("codex");
    let mut c = ModelCost::new(&dir);
    let t = out(1.0).unwrap();
    assert_eq!(c.points_per_dollar(Some("gpt-6.3-astra")), DEFAULT_POINTS_PER_DOLLAR);
    assert_eq!(c.points_per_dollar(None), DEFAULT_POINTS_PER_DOLLAR);
    assert!((c.weeks(Some("gpt-6.3-astra"), &t) - DEFAULT_POINTS_PER_DOLLAR / 100.0).abs() < 1e-12);
    // seven cheap spans of the new model: still the default, never cheaper
    let mut at = 100;
    let mut used = 0.10;
    let mut lines = 0;
    for _ in 0..7 {
        c.take(&seen(at, 2, used, None), Some("m")).unwrap();
        at += 1;
        // ten points for $1000: 0.01 a dollar
        used += 0.10;
        lines += usize::from(c.take(&seen(at, 2, used, out(1000.0)), Some("m")).unwrap().is_some());
        at += 1;
    }
    assert_eq!(lines, 7);
    let f = c.fits().iter().find(|f| f.model == "m").unwrap().clone();
    assert!((f.fitted.unwrap() - 0.01).abs() < 1e-6 && f.led == 7, "{f:?}");
    assert_eq!(c.points_per_dollar(Some("m")), DEFAULT_POINTS_PER_DOLLAR);
    // the eighth makes it measured, and the file carries it over a restart
    c.take(&seen(at, 2, 0.90, out(1000.0)), Some("m")).unwrap().expect("a span closes");
    assert!((c.points_per_dollar(Some("m")) - 0.01).abs() < 1e-6, "{}", c.points_per_dollar(Some("m")));
    let again = ModelCost::new(&dir);
    assert_eq!(again.points_per_dollar(Some("m")), c.points_per_dollar(Some("m")));
    assert_eq!(again.points_per_dollar(Some("other")), DEFAULT_POINTS_PER_DOLLAR);
}

#[test]
fn codex_cost_a_span_ends_without_a_line_on_full_reset_or_renewal() {
    let tmp = marspot_term::test_env::TempDir::new("codex-model-cost-ends");
    let mut c = ModelCost::new(&tmp.join("codex"));
    // the first reading only starts the span: its reply came before
    assert_eq!(c.take(&seen(1, 1, 0.50, out(500.0)), Some("m")).unwrap(), None);
    assert_eq!(c.take(&seen(2, 1, 0.53, out(5.0)), Some("m")).unwrap(), None);
    // used up: what follows is paid in credits
    assert_eq!(c.take(&seen(3, 1, 1.0, out(5.0)), Some("m")).unwrap(), None);
    assert_eq!(c.take(&seen(4, 1, 0.20, out(5.0)), Some("m")).unwrap(), None, "starts again");
    assert_eq!(c.take(&seen(5, 1, 0.24, out(5.0)), Some("m")).unwrap(), None);
    // a claimed reset reads far lower than the span's high
    assert_eq!(c.take(&seen(6, 1, 0.01, out(5.0)), Some("m")).unwrap(), None);
    assert_eq!(c.take(&seen(7, 1, 0.05, out(5.0)), Some("m")).unwrap(), None);
    // a reading a point low is another pane's late one, not a reset
    assert_eq!(c.take(&seen(8, 1, 0.04, out(5.0)), Some("m")).unwrap(), None);
    let line = c.take(&seen(9, 1, 0.06, out(5.0)), Some("m")).unwrap().expect("five points from 0.01");
    assert!(line.contains("\t5.00\tm=15.000000"), "{line}");
    // the other account's span is its own
    assert_eq!(c.take(&seen(10, 2, 0.30, out(5.0)), Some("m")).unwrap(), None);
    let mut renewed = seen(11, 1, 0.30, out(5.0));
    renewed.week = Some((0.30, WEEK + 7 * 86_400));
    assert_eq!(c.take(&renewed, Some("m")).unwrap(), None, "a renewed week starts again");
    assert_eq!(c.spans.len(), 1);
}

#[test]
fn codex_cost_models_the_spans_do_not_determine_keep_the_default() {
    // m ran alone over ten spans at 0.01 points a dollar
    let mut spans: Vec<Span> = (0..10).map(|k| span(0.01 * (500.0 + 50.0 * k as f64), &[("m", 500.0 + 50.0 * k as f64)])).collect();
    // two new models share one span; z made no cost at all.  These amounts
    // leave about 6e-11 of rounding where y's pivot would be, which an
    // absolute zero test would take for a pivot
    spans.push(span(5.0, &[("x", 446.4), ("y", 580.3), ("z", 0.0)]));
    let fits = fit(&spans);
    let got = |m: &str| fits.iter().find(|f| f.model == m).cloned();
    assert!((got("m").unwrap().fitted.unwrap() - 0.01).abs() < 1e-9, "{fits:?}");
    assert_eq!(got("x").unwrap().fitted, None, "{fits:?}");
    assert_eq!(got("y").unwrap().fitted, None, "{fits:?}");
    assert_eq!(got("z"), None, "a model with no cost has no column");
    let c = ModelCost { path: PathBuf::new(), open: IdMap::default(), spans, fits };
    assert!((c.points_per_dollar(Some("m")) - 0.01).abs() < 1e-9);
    assert_eq!(c.points_per_dollar(Some("x")), DEFAULT_POINTS_PER_DOLLAR);
    assert_eq!(c.points_per_dollar(Some("y")), DEFAULT_POINTS_PER_DOLLAR);
}

#[test]
fn codex_cost_a_two_point_drop_is_not_a_reset() {
    let tmp = marspot_term::test_env::TempDir::new("codex-model-cost-two-down");
    let mut c = ModelCost::new(&tmp.join("codex"));
    assert_eq!(c.take(&seen(1, 1, 0.07, out(5.0)), Some("m")).unwrap(), None);
    // 0.07 and 0.05 read 7.000000000000001 and 5 unrounded: more than two
    assert_eq!(c.take(&seen(2, 1, 0.05, out(5.0)), Some("m")).unwrap(), None);
    let line = c.take(&seen(3, 1, 0.12, out(5.0)), Some("m")).unwrap().expect("five points from 0.07");
    assert!(line.contains("\t5.00\tm=10.000000"), "{line}");
}

#[test]
fn codex_cost_a_five_point_span_closes() {
    let tmp = marspot_term::test_env::TempDir::new("codex-model-cost-five");
    let mut c = ModelCost::new(&tmp.join("codex"));
    assert_eq!(c.take(&seen(1, 1, 0.07, None), Some("m")).unwrap(), None);
    // 0.12 - 0.07 reads 4.999999999999999 points unrounded
    let line = c.take(&seen(2, 1, 0.12, out(5.0)), Some("m")).unwrap().expect("five points from 0.07");
    assert!(line.contains("\t5.00\tm=5.000000"), "{line}");
}
