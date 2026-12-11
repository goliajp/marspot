//! Two lines of a decision's inputs set side by side: the shell's
//! logged line and the run's, field by field, and which inputs alone
//! turn one decision into the other.

use crate::quota::replay::{Inputs, Kind};

/// The inputs two lines read, field by field: the names of the fields
/// that differ (`acc.P3.r`, `rate`, `day`, …).
pub fn differ(rec: &str, sim: &str) -> Vec<String> {
    let mut d = Vec::new();
    let (Some(a), Some(b)) = (Inputs::decode(rec), Inputs::decode(sim)) else {
        return vec!["kind".to_string()];
    };
    let near = |x: f64, y: f64, tol: f64| (x - y).abs() <= tol.max(1e-9);
    let mut f = |name: String, same: bool| {
        if !same {
            d.push(name);
        }
    };
    f("here".into(), a.here == b.here);
    f("class".into(), a.mover.class == b.mover.class);
    f("rate".into(), near(a.mover.rate, b.mover.rate, 0.1 * a.mover.rate.abs()));
    f("bf".into(), near(a.b_f, b.b_f, 0.1 * a.b_f.abs()));
    f("bn".into(), near(a.b_n, b.b_n, 0.1 * a.b_n.abs()));
    for q in &a.accounts {
        let Some(r) = b.accounts.iter().find(|r| r.id == q.id) else {
            f(format!("acc.P{}", q.id), false);
            continue;
        };
        f(format!("acc.P{}.r", q.id), near(q.r, r.r, 0.015));
        f(format!("acc.P{}.f", q.id), near(q.f, r.f, 0.015));
        f(format!("acc.P{}.t", q.id), near(q.t, r.t, 0.5));
        f(format!("acc.P{}.open", q.id), q.open == r.open);
    }
    let rule = |l: &str, k: &str| l.split(' ').find_map(|w| w.strip_prefix(k)?.strip_prefix('=')).map(str::to_string);
    f("day".into(), rule(rec, "day") == rule(sim, "day"));
    match (&a.kind, &b.kind) {
        (Kind::Rest { keeper, since_move_h, left, band_last_hour, stale_feed, speed_known, keeps_restricted, moves_week, .. }, Kind::Rest { keeper: k2, since_move_h: s2, left: l2, band_last_hour: b2, stale_feed: st2, speed_known: sk2, keeps_restricted: kr2, moves_week: w2, .. }) => {
            f("keeper".into(), keeper == k2);
            f("since".into(), match (since_move_h, s2) {
                (Some(x), Some(y)) => near(*x, *y, 0.1),
                (x, y) => x.is_none() && y.is_none(),
            });
            f("left".into(), left.iter().map(|x| x.0).eq(l2.iter().map(|x| x.0)));
            f("band".into(), band_last_hour == b2);
            f("stale_feed".into(), stale_feed == st2);
            f("known".into(), speed_known == sk2);
            f("keeps".into(), keeps_restricted == kr2);
            // lines written before the weekly count carry none
            f("week".into(), !rec.contains(" week=") || moves_week == w2);
        }
        (Kind::Out { .. }, Kind::Out { .. }) | (Kind::Busy { .. }, Kind::Busy { .. }) => {}
        _ => f("kind".into(), false),
    }
    d
}

/// The groups of inputs that each alone, taken from `sim` into `rec`,
/// turn the shell's decision into the run's: what made them differ.
pub fn attribute(rec: &str, sim: &str) -> Vec<&'static str> {
    use crate::quota::replay::Rule;
    let (Some(a), Some(b)) = (Inputs::decode(rec), Inputs::decode(sim)) else { return vec!["kind"] };
    let decide = |i: &Inputs, rule: Rule| i.decide_by(&i.plan(), rule);
    let target = decide(&b, Rule::of_line(sim));
    let mut out = Vec::new();
    let swap = |g: &str| -> (Inputs, Rule) {
        let mut x = a.clone();
        let mut rule = Rule::of_line(rec);
        let acc = |x: &mut Inputs, f: &dyn Fn(&mut crate::quota::Quant, &crate::quota::Quant)| {
            for q in x.accounts.iter_mut() {
                if let Some(r) = b.accounts.iter().find(|r| r.id == q.id) {
                    f(q, r);
                }
            }
        };
        match g {
            "open" => acc(&mut x, &|q, r| q.open = r.open),
            "f" => acc(&mut x, &|q, r| q.f = r.f),
            "r" => acc(&mut x, &|q, r| q.r = r.r),
            "t" => acc(&mut x, &|q, r| (q.t, q.tf) = (r.t, r.tf)),
            "loads" => x.loads = b.loads.clone(),
            "demand" => (x.b_f, x.b_n) = (b.b_f, b.b_n),
            "mover" => x.mover = b.mover,
            "here" => x.here = b.here,
            "day" => rule = Rule::of_line(sim),
            "rest" => x.kind = b.kind.clone(),
            _ => {}
        }
        (x, rule)
    };
    for g in ["open", "f", "r", "t", "loads", "demand", "mover", "here", "day", "rest"] {
        let (x, rule) = swap(g);
        if decide(&x, rule) == target {
            out.push(g);
        }
    }
    out
}
