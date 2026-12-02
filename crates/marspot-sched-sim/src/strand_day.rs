//! `sched-sim strand-day`: a made-up day and a half shaped like a day
//! that stranded Fable room: most accounts near the end of their week
//! with Fable window left, other-model work sitting on several of them,
//! one fresh account and one with week left but its window spent, Fable
//! panes short of window.  Every number here is invented; the trace's
//! times start at an arbitrary second.

use marspot_agent::sched::sim::r#gen::line::Out;

/// The trace's first second (arbitrary).
pub const T0: i64 = 1_900_000_800;
pub const SPAN_H: i64 = 36;
const CELL_S: i64 = 300;
const CYCLE_S: i64 = 1800;
const BUSY_S: i64 = 1200;

/// `(account, week used, Fable window used, hours to renewal)`.
const ACCOUNTS: [(u8, f64, f64, i64); 9] = [
    (1, 0.80, 0.70, 20),
    (2, 0.55, 0.95, 30),
    (3, 0.75, 0.50, 8),
    (4, 0.95, 0.95, 34),
    (5, 0.45, 0.35, 26),
    (6, 0.85, 0.80, 14),
    (7, 0.70, 0.98, 4),
    (8, 0.70, 0.40, 18),
    (9, 0.00, 0.00, 160),
];

/// `(pane, account, Fable class, points an hour while busy, Fable share)`.
const PANES: [(u64, u8, bool, f64, f64); 11] = [
    (11, 5, true, 1.6, 0.9),
    (12, 8, true, 1.2, 0.95),
    (13, 3, true, 0.6, 1.0),
    (14, 1, true, 1.5, 0.47),
    (21, 8, false, 2.0, 0.0),
    (22, 1, false, 1.5, 0.02),
    (23, 6, false, 0.8, 0.0),
    (24, 3, false, 0.6, 0.0),
    (25, 5, false, 0.5, 0.1),
    (26, 2, false, 0.4, 0.0),
    (27, 7, false, 0.3, 0.0),
];

/// The trace's text.
pub fn text() -> String {
    let mut l: Vec<(i64, String)> = Vec::new();
    for (id, week, fable, h) in ACCOUNTS {
        let acct = format!("P{id}");
        let r = T0 + h * 3600;
        l.push(Out::new(T0, "acct").kv("agent", "claude").kv("acct", &acct).kv("week_renews", r).kv("fable_renews", r).done());
        let read = Out::new(T0, "read").kv("agent", "claude").kv("sid", 0).kv("acct", &acct).kv("week", week).kv("fable", fable);
        l.push(read.kv("week_renews", r).kv("fable_renews", r).done());
    }
    let end = T0 + SPAN_H * 3600;
    for (k, (sid, on, fable, rate, phi)) in PANES.into_iter().enumerate() {
        let acct = format!("P{on}");
        let class = if fable { "fable" } else { "plain" };
        let base = |at: i64, kind: &str| Out::new(at, kind).kv("agent", "claude").kv("sid", sid);
        l.push(base(T0, "pane").kv("acct", &acct).kv("class", class).kv("proj", format!("proj-{k:02}")).done());
        // panes start their cycles a few minutes apart so they rest apart
        let mut t = T0 + 60 + (k as i64 * 170) % CYCLE_S;
        while t + BUSY_S < end {
            l.push(base(t, "turn").kv("acct", &acct).kv("state", "busy").done());
            let mut c = t;
            while c < t + BUSY_S {
                let pts = rate * CELL_S as f64 / 3600.0;
                for (cls, x) in [("fable", pts * phi), ("other", pts * (1.0 - phi))] {
                    if x > 0.0 {
                        l.push(base(c, "use").kv("acct", &acct).kv("class", cls).kv("pts", format!("{x:.4}")).done());
                    }
                }
                c += CELL_S;
            }
            l.push(base(t + BUSY_S, "turn").kv("acct", &acct).kv("state", "rest").done());
            t += CYCLE_S;
        }
    }
    marspot_sort::by_key(&mut l, |x| x.0);
    l.into_iter().map(|x| x.1).collect()
}
