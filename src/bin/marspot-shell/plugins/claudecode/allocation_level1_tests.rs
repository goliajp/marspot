use super::*;
use super::super::allocation_inputs::Snapshot;
use marspot_agent::sched::reset::{Supply, WeekCut};

const NOW: i64 = 1_795_600_000;

fn account(profile: u8, week_used: f64, supply: Vec<Supply>) -> AccountIn {
    AccountIn {
        profile,
        week_used,
        fable_used: Some(0.9),
        fable_known: true,
        week_renews: NOW + 58 * 3600,
        fable_renews: NOW + 58 * 3600,
        open: true,
        measured_at: NOW - 60,
        supply,
        five: None,
    }
}

fn view(accounts: &[AccountIn], b_f: f64, b_n: f64) -> View {
    let snap = Snapshot { now: NOW, accounts: accounts.to_vec(), ..Snapshot::default() };
    let mut v = View::from_rates(&snap, &[], 0.0);
    (v.b_f, v.b_n) = (b_f, b_n);
    v
}

fn window_reset() -> Supply {
    Supply { week: false, window: true, gives_back_week: true, week_cut: WeekCut::Nothing, moves_week: false, requires_limit: true, starts_h: 0.0, ends_h: None, left: 1, usable_below_left: None }
}

#[test]
fn allocation_level1_inputs_read_accounts_without_resets_and_round_the_scan_rates() {
    let a = [account(3, 0.93, vec![window_reset()]), account(7, 0.5, Vec::new())];
    let v = view(&a, 0.01234, 0.03456);
    let i = inputs(&a, &v, None, 0.0, NOW);
    // the reset is an offer, not counted into the reading
    assert!((i.accounts[0].r - 0.07).abs() < 1e-9, "{:?}", i.accounts[0]);
    assert!((i.accounts[0].f - KAPPA_FABLE * 0.1).abs() < 1e-9);
    assert_eq!(i.offers, vec![Offer { account: 3, supply: window_reset() }]);
    assert!((i.demand[0] - 0.012).abs() < 1e-12 && (i.demand[1] - 0.035).abs() < 1e-12, "{:?}", i.demand);
    // no forecast: the reserve at the level; the readings' slope floors Fable
    assert_eq!(i.prudent, i.demand[0]);
    assert!(i.buckets.is_empty());
    assert_eq!(i.band, Band::DEFAULT);
    let i = inputs(&a, &v, None, 0.02, NOW);
    assert_eq!(i.demand[0], 0.02);
}

#[test]
fn allocation_level1_is_worked_out_when_its_inputs_change_and_logged_when_its_line_does() {
    let mut a = vec![account(3, 0.93, Vec::new()), account(7, 0.5, Vec::new())];
    let mut p = ClassPlan::default();
    let first = p.scan(&a, &view(&a, 0.012, 0.03), None, 0.0, NOW);
    let tags: Vec<&str> = first.iter().map(|l| l.0).collect();
    assert_eq!(tags, TAGS, "the first plan logs every line");
    let (line, acct, price, scen) = (&first[0].1, &first[1].1, &first[2].1, &first[3].1);
    assert!(line.starts_with("served=") && !line.contains(" P3=") && !line.contains("scen="), "{line}");
    assert!(acct.starts_with("acct=3:") && acct.contains(",7:"), "{acct}");
    assert!(price.starts_with("price=3:") && price.contains(",7:"), "{price}");
    assert!(scen.starts_with("scen=lo:") && scen.contains(" unserved_min=") && scen.contains(" qprice=3:"), "{scen}");
    // the same inputs a scan later: nothing worked out, nothing logged
    assert!(p.scan(&a, &view(&a, 0.012, 0.03), None, 0.0, NOW + 2).is_empty());
    // scan rates that round the same: nothing
    assert!(p.scan(&a, &view(&a, 0.0121, 0.0301), None, 0.0, NOW + 4).is_empty());
    // a new reading: a new plan and a new line
    a[0].week_used = 0.95;
    a[0].measured_at = NOW;
    let again = p.scan(&a, &view(&a, 0.012, 0.03), None, 0.0, NOW + 6);
    assert_eq!(again.first().map(|l| l.0), Some("sched.level1"), "a new reading changes the line");
    assert_ne!(&again[0].1, line);
    // no account, no plan
    assert!(ClassPlan::default().scan(&[], &view(&[], 0.01, 0.01), None, 0.0, NOW).is_empty());
}

/// What the logger puts before the text of a line tagged `tag`, at its
/// longest: time, ms, level, component, pid, thread, tag, tabs, newline.
fn prefix_max(tag: &str) -> usize {
    24 + 13 + 5 + 5 + 5 + 12 + tag.len() + 8
}
const LOGX_MAX_LINE: usize = 480;

fn fits(tag: &str, line: &str) {
    assert!(prefix_max(tag) + line.len() <= LOGX_MAX_LINE, "{tag}: {} bytes: {line}", line.len());
}

#[test]
fn allocation_level1_every_line_for_16_accounts_fits_under_the_loggers_cap() {
    // half renew inside the day, nothing used: much held; demand far above supply: much unserved
    let acc: Vec<Quant> = (84..=99u8)
        .map(|i| {
            let t = if i % 2 == 0 { f64::from(i - 80) } else { 100.0 + f64::from(i - 80) };
            Quant { id: i, r: 0.9, f: 0.5, t, tf: t, open: true, stale: false, window_unread: false, five: None }
        })
        .collect();
    let w = World { accounts: &acc, window_full: KAPPA_FABLE, demand: [0.2, 0.4], prudent: 0.2, buckets: &[], offers: &[], closures: &[], last_pi: None };
    let ids: Vec<u8> = acc.iter().map(|q| q.id).collect();
    let plan = level1::plan_in(&w, Band::DEFAULT);
    let sc = plan.scen.as_ref().expect("asked for");
    let lines = [plan.line(), plan.acct_line(&ids), plan.price_line(&ids), sc.line(&ids), sc.now_line(&ids)];
    for (tag, line) in TAGS.into_iter().zip(&lines) {
        fits(tag, line);
    }
    assert!(lines[1].contains(",99:") && lines[2].contains(",99:") && lines[3].contains(",hi:u") && lines[3].contains(",99:") && lines[4].contains(",99:"), "{lines:?}");
    // every amount at its widest, 9999.9 points (9999.99 on the class line),
    // four claims (the most swept), every price present at its largest
    let wide = level1::Scenario { demand: [0.0; 2], served: [0.0; 2], unserved: [99.999; 2], renewal_lapse: [99.999; 2], held: [99.999; 2], price: vec![Some([2.0; 2]); 16], now_price: vec![Some([2.0; 2]); 16], claims: 0 };
    let scen = level1::Scenarios { each: [wide.clone(), wide.clone(), wide], price: vec![Some([2.0; 2]); 16], now_price: vec![Some([2.0; 2]); 16], unserved_min: 99.999 };
    let claim = level1::Claim { account: 99, offer: 99, at_h: 168.0, value: 99.999 };
    let money = level1::Money { lapsed: 99.999, reserve_taken: 99.999, offers_lost: 99.999, total: 99.999 };
    let widest = Level1 {
        cuts: vec![0.0, 1.0],
        reserve: vec![99.999; 16],
        spare: vec![99.999; 16],
        unserved: [vec![99.999], vec![99.999]],
        served: [99.999; 2],
        pi: 1.0,
        price: vec![Some([1.0; 2]); 16],
        money,
        claims: vec![claim; 4],
        combos: 16,
        tf_early: 16,
        scen: None,
    };
    let lines = [widest.line(), widest.acct_line(&ids), widest.price_line(&ids), scen.line(&ids), scen.now_line(&ids)];
    for (tag, line) in TAGS.into_iter().zip(&lines) {
        fits(tag, line);
        assert!(!line.contains("…"), "{line}");
    }
}

/// An account whose renewal the feed omits is read as renewing a week
/// from each scan, so the plan's key moves with the scan.
#[test]
fn allocation_level1_key_of_an_account_without_a_renewal_moves_with_the_scan() {
    use marspot_agent::types::account::{Account, Scope, Span, Window};
    let read = |at| {
        let week = Window { span: Span::Week, scope: Scope::All, used: Some(0.5), renews_at: None, observed_at: NOW - 60, inside: None };
        let a = Account { agent: "claude", profile: 3, billing_group: None, windows: vec![week], grants: None, wallet: None, refusing: Some(false) };
        super::super::allocation_inputs::account_in(&a, at).unwrap()
    };
    let named = |at| AccountIn { fable_used: None, week_renews: at + 604_800, fable_renews: at + 604_800, ..account(3, 0.5, Vec::new()) };
    let of = |a: AccountIn| {
        let a = [a];
        key(&a, None, &inputs(&a, &view(&a, 0.012, 0.03), None, 0.0, NOW))
    };
    assert_eq!(of(read(NOW)), of(named(NOW)));
    assert_eq!(of(read(NOW + 2)), of(named(NOW + 2)));
    assert_ne!(of(read(NOW)), of(read(NOW + 2)));
}
