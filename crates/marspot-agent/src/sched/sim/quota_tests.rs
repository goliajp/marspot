use super::acct::{Windowed, Credited, KAPPA};
use super::script::{Quota, WindowInit, PaneScript, Script, Turn};
use super::*;

fn close(a: f64, b: f64, what: &str) {
    assert!((a - b).abs() < 1e-9, "{what}: {a} != {b}");
}

#[test]
fn sched_sim_quota_fable_alone_ends_at_half_the_week_and_the_whole_window() {
    let mut a = Windowed { id: 1, w: 1.0, v: KAPPA, renew: 0, lost: false };
    for _ in 0..500 {
        a.take(0.001, 0.0);
    }
    close(a.w, 0.5, "the week half spent");
    close(a.v, 0.0, "the window spent");
    a.take(0.0, 0.2);
    close(a.w, 0.3, "other models still take the rest of the week");
    a.take(0.1, 0.0);
    close(a.w, 0.3, "Fable takes nothing more");
}

#[test]
fn sched_sim_quota_resets() {
    let mut a = Windowed { id: 1, w: 0.2, v: 0.0, renew: 0, lost: false };
    a.reset_fable(0.5);
    close(a.v, KAPPA, "the window filled");
    close(a.w, 0.6, "half the week used given back");
    a.take(0.3, 0.3);
    a.reset_full();
    close(a.w, 1.0, "full");
    close(a.v, KAPPA, "full window");
    let left = a.renew();
    close(left.w, 1.0, "a renewal leaves what was left");
}

#[test]
fn sched_sim_quota_credits_pay_from_lots_by_expiry_and_lots_lapse() {
    let mut c = Credited { id: 1, w: 0.01, renew: 0, lots: vec![(100.0, 50), (1000.0, 500)], chi: 209.0 };
    let (paid, short) = c.take(0.02, 10);
    close(paid, 209.0, "a point beyond the week at 209 credits");
    close(short, 0.0, "the lots pay it");
    close(c.lots[0].0, 891.0, "the early lot paid first and gone");
    assert_eq!(c.lots.len(), 1);
    close(c.expire(600), 891.0, "the late lot lapses at its expiry");
    let (paid, short) = c.take(0.01, 700);
    assert_eq!(paid, 0.0);
    close(short, 0.01, "nothing left to pay from");
}

/// Two accounts, one pane busy from the start at `rate`.
fn one(fable_main: bool, rate: [f64; 2], acct: (f64, f64)) -> Script {
    let end = 6 * 3600;
    let windowed = vec![WindowInit { id: 1, w: acct.0, v: acct.1, renew: vec![30 * 24 * 3600] }, WindowInit { id: 2, w: 1.0, v: KAPPA, renew: vec![30 * 24 * 3600] }];
    let turns = vec![Turn { at: 1, until: end - 1, rate, attended: false, rest: false }];
    let panes = vec![PaneScript { sid: 1, quota: Quota::Window, on: 1, fable_main, born: 0, end, ctx: 100_000, ctx_per_week: 0.0, turns }];
    Script { end, windowed, credited: Vec::new(), panes, resets: Vec::new(), resets_per_day: [0.0; 2], samples: Vec::new(), hours: vec![[0.0; 2]; 6], origin: 0, desks: Default::default(), states: Default::default(), helpers: Default::default() }
}

fn ran(s: &Script) -> Outcome {
    let mut c = Config::new(s, Kind::Today, "unit", 1);
    c.warmup = 0;
    run(&c)
}

#[test]
fn sched_sim_refusal_of_a_fable_pane_where_the_window_is_spent() {
    // Fable main, the window spent while the week is not: refused
    let o = ran(&one(true, [0.01, 0.0], (0.5, 0.0)));
    assert_eq!(o.sum.refusals, 1, "{:?}", o.sum);
    // another model's pane on the same account: its Fable share falls to
    // other models, no refusal
    let o = ran(&one(false, [0.01, 0.01], (0.5, 0.0)));
    assert_eq!(o.sum.refusals, 0, "{:?}", o.sum);
    assert_eq!(o.sum.unmet, 0.0);
}

#[test]
fn sched_sim_an_account_runs_out_at_the_second_worked_out() {
    // 0.125 weeks at 0.5 an hour: 900 s after the turn starts at 1
    let s = one(false, [0.0, 0.5], (0.125, 0.0));
    let moved: Vec<_> = o_lines(&s).into_iter().filter(|l| l.1 == "sim.switch").collect();
    assert_eq!(moved.first().map(|l| l.0), Some(901), "refused and moved at the run-out second: {moved:?}");
}

fn o_lines(s: &Script) -> Vec<(i64, &'static str, String)> {
    ran(s).log
}

/// Refused at its first turn, with nowhere to go: the turns after it ask
/// for nothing new, and are no refusals of their own.
#[test]
fn sched_sim_a_refused_pane_is_refused_once_until_it_has_room() {
    let mut s = one(true, [0.01, 0.0], (0.5, 0.0));
    s.windowed.truncate(1);
    s.panes[0].turns = (0..5).map(|k| Turn { at: 1 + k * 3600, until: 1801 + k * 3600, rate: [0.01, 0.0], attended: false, rest: false }).collect();
    let o = ran(&s);
    assert_eq!(o.sum.refusals, 1, "{:?}", o.sum);
    // all it asked but the refusal's quarter of an hour, priced there
    close(o.sum.unmet, 0.0225, "short");
    s.windowed[0].renew = vec![9000];
    let o = ran(&s);
    assert_eq!(o.sum.refusals, 1, "served again from the renewal on: {:?}", o.sum);
    assert!((o.sum.unmet - 0.0125).abs() < 1e-4, "{:?}", o.sum);
}
