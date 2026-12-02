//! The generator keeps a pane's recorded class with its other-model use,
//! and keeps the seats of panes open at a trace's end taken.

use super::line::{Out, records};
use super::*;
use crate::sched::sim::world::world;

const MON: i64 = 1_795_964_400;
const H: i64 = 3600;
const WEEK: i64 = 7 * 24 * H;

/// Made-up: one account; panes open from the start to the end, busy 60 s
/// every 300 s; pane `k` is named `classes[k]` and spends `phi` of a
/// point an hour on Fable and the rest on other models.
fn trace(classes: &[&str], phi: f64, hours: i64) -> String {
    let mut l: Vec<(i64, String)> = Vec::new();
    let r = MON + 50 * H;
    l.push(Out::new(MON, "acct").kv("agent", "alpha").kv("acct", "P1").kv("week_renews", r).kv("fable_renews", r).done());
    l.push(Out::new(MON, "read").kv("agent", "alpha").kv("sid", 0).kv("acct", "P1").kv("week", 0.25).kv("fable", 0.5).kv("week_renews", r).kv("fable_renews", r).done());
    for (k, class) in classes.iter().enumerate() {
        let base = |at: i64, kind: &str| Out::new(at, kind).kv("agent", "alpha").kv("sid", 100 + k);
        l.push(base(MON, "pane").kv("acct", "P1").kv("class", *class).kv("proj", format!("proj-0{k}")).done());
        let mut t = MON + 240;
        while t + 60 < MON + hours * H {
            l.push(base(t, "turn").kv("state", "busy").done());
            l.push(base(t + 60, "turn").kv("state", "rest").done());
            l.push(base(t, "use").kv("class", "fable").kv("pts", phi / 12.0).done());
            l.push(base(t, "use").kv("class", "other").kv("pts", (1.0 - phi) / 12.0).done());
            t += 300;
        }
    }
    marspot_sort::by_key(&mut l, |x| x.0);
    l.into_iter().map(|x| x.1).collect()
}

#[test]
fn sim_a_fable_pane_mostly_on_other_models_stays_a_fable_pane() {
    let fit = fit(&trace(&["fable"], 0.3, 72)).unwrap();
    let text: String = generate(&fit, world("base").unwrap(), 1, 1).into_iter().map(|l| l.1).collect();
    let recs = records(&text);
    let fable_panes: Vec<&str> = recs.iter().filter(|r| r.kind == "pane" && r.get("class") == Some("fable")).filter_map(|r| r.get("sid")).collect();
    assert!(!fable_panes.is_empty() && recs.iter().all(|r| r.kind != "pane" || r.get("class") != Some("plain")), "every pane is a Fable pane");
    let other: f64 = recs.iter().filter(|r| r.kind == "use" && r.get("class") == Some("other") && r.get("sid").is_some_and(|s| fable_panes.contains(&s))).map(|r| r.num("pts").unwrap_or(0.0)).sum();
    let all: f64 = recs.iter().filter(|r| r.kind == "use").map(|r| r.num("pts").unwrap_or(0.0)).sum();
    assert!(all > 0.0 && (other / all - 0.7).abs() < 1e-3, "the Fable panes' other-model share: {other} of {all}");
}

#[test]
fn sim_a_seat_open_at_the_end_is_taken_again_for_the_whole_run() {
    let fit = fit(&trace(&["plain", "plain"], 0.0, 72)).unwrap();
    let text: String = generate(&fit, world("base").unwrap(), 2, 8).into_iter().map(|l| l.1).collect();
    let recs = records(&text);
    let last_week: f64 = recs.iter().filter(|r| r.kind == "use" && r.at >= MON + 7 * WEEK).map(|r| r.num("pts").unwrap_or(0.0)).sum();
    // two seats, each a twelfth of a point every five minutes
    let want = 2.0 * 168.0;
    assert!((last_week - want).abs() < 0.25 * want, "the last week's use {last_week:.1} against {want:.1}");
    let births = recs.iter().filter(|r| r.kind == "pane" && r.get("end").is_none()).count();
    assert!(births > 2, "the seats were taken again ({births} panes)");
}
