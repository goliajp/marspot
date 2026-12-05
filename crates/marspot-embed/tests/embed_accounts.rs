//! A hosted session's lease in the shared accounts directory: written
//! at its start and held by its session process, kept through a host
//! killed or a session process started again, given back at its end;
//! a named account without room, and a lease of a newer format, refuse
//! a start before anything runs.

mod support;

use marspot_accounts::usage::{self, AccountUsage, Readings, WindowReading};
use marspot_accounts::{Dir, Holder, Lease, lease};
use support::{HOST, Sandbox, alive, kill9_gone};

fn accounts(sb: &Sandbox) -> Dir {
    Dir::at(sb.dir.join("accounts"))
}

fn readings(sb: &Sandbox, used: &[(u8, f64)]) {
    let now = marspot_accounts::unix_now();
    let rows = used
        .iter()
        .map(|(p, u)| AccountUsage {
            profile: *p,
            label: format!("P{p}"),
            open: true,
            read_at: now,
            windows: vec![WindowReading { name: "week".into(), used: *u, resets_at: Some(now + 50 * 3600) }],
            refused_at: None,
            missed_at: None,
        })
        .collect();
    accounts(sb).create().unwrap();
    usage::write(&accounts(sb), &Readings { agent: marspot_accounts::Agent::Claude, read_at: now, accounts: rows }).unwrap();
}

/// The leases of session `id` that count now.
fn leases_of(sb: &Sandbox, id: u64) -> Vec<Lease> {
    let all = lease::live(&accounts(sb), marspot_accounts::unix_now()).unwrap();
    all.into_iter().filter(|l| l.holder == Holder::Embed(HOST.into()) && l.session == id).collect()
}

#[test]
fn embed_a_lease_lives_with_the_session_process_and_goes_at_its_end() {
    let sb = Sandbox::new();
    readings(&sb, &[(1, 0.1)]);
    let mut h = sb.host();
    let id = h.start(&sb, "w1");
    h.wait_state(id, "AwaitingInput", 20);
    let l3 = sb.l3_pid(id);
    let held = leases_of(&sb, id);
    assert_eq!(held.iter().map(|l| (l.pid, l.profile)).collect::<Vec<_>>(), [(l3, 1)], "held by the session process");

    // the host dies: the session runs on and so does its lease
    h.kill9();
    assert_eq!(leases_of(&sb, id), held);
    let mut h = sb.host();
    h.wait_line(10, |l| l.contains(&format!("SessionRestored {{ s: SessionId({id}), how: Reattached }}")));
    assert_eq!(leases_of(&sb, id), held, "attached again, the same lease");

    // the session process dies with the host away: started again, the
    // session keeps its account under its new process
    h.kill9();
    kill9_gone(l3);
    let mut h = sb.host();
    h.wait_line(30, |l| l.contains(&format!("SessionRestored {{ s: SessionId({id}), how: Resumed }}")));
    let l3b = sb.l3_pid(id);
    assert_ne!(l3b, l3);
    assert_eq!(leases_of(&sb, id).iter().map(|l| (l.pid, l.profile)).collect::<Vec<_>>(), [(l3b, 1)]);

    assert!(h.cmd(&format!("end {id}")).starts_with("ok end"));
    h.wait_state(id, "Gone", 10);
    assert!(!alive(l3b));
    assert!(lease::read_all(&accounts(&sb)).unwrap().is_empty(), "no lease is left, counting or not");
}

#[test]
fn embed_no_room_and_a_newer_lease_format_refuse_a_start() {
    let sb = Sandbox::new();
    readings(&sb, &[(1, 0.9995), (2, 0.9995)]);
    let mut h = sb.host();
    let named = h.cmd(&format!("start w1 {} 1 0 p", sb.work().display()));
    assert!(named.starts_with("err start no Claude account"), "{named}");
    assert!(named.contains("; P1 week 100%") && named.contains("; P2 week 100%"), "every account's reading: {named}");
    let auto = h.cmd(&format!("start w2 {} auto 0 p", sb.work().display()));
    assert!(auto.starts_with("err start no Claude account") && auto.contains("P2 week"), "{auto}");
    assert!(sb.logged("start").is_empty(), "no agent was started");

    readings(&sb, &[(1, 0.1)]);
    let newer = r#"{"v":2,"agent":"claude","profile":1,"pid":1,"holder":"app","session":1,"at":1}"#;
    std::fs::write(accounts(&sb).leases().join("app-1-1-0.lease"), newer).unwrap();
    let refused = h.cmd(&format!("start w3 {} auto 0 p", sb.work().display()));
    assert!(refused.starts_with("err start lease format speaks version 2"), "{refused}");
    std::fs::remove_file(accounts(&sb).leases().join("app-1-1-0.lease")).unwrap();
    let id = h.start(&sb, "w4");
    h.wait_state(id, "AwaitingInput", 20);
    assert_eq!(leases_of(&sb, id).len(), 1);
}

/// A session the host placed by a pick hands no account on: a helper
/// its agent starts without naming one is placed in turn, here on the
/// other account once the parent's has filled.
#[test]
fn embed_a_helper_of_a_picked_session_is_picked_again() {
    let sb = Sandbox::new();
    readings(&sb, &[(1, 0.1)]);
    let mut h = sb.host();
    let a = h.cmd(&format!("start w1 {} auto 0 p", sb.work().display()));
    let parent: u64 = a.strip_prefix("ok start ").unwrap_or_else(|| panic!("{a}")).trim().parse().unwrap();
    h.wait_state(parent, "AwaitingInput", 20);
    assert_eq!(leases_of(&sb, parent).iter().map(|l| l.profile).collect::<Vec<_>>(), [1]);

    readings(&sb, &[(1, 0.9995), (2, 0.1)]);
    assert!(h.cmd(&format!("say {parent} next t1 FAKE-HELPER")).starts_with("ok say"));
    let ended = h.wait_line(40, |l| l.contains("HelperEnded {"));
    assert!(ended.contains("why: Done"), "{ended}");
    let id: u64 = ended.split("HelperId(").nth(1).unwrap().split(')').next().unwrap().parse().unwrap();
    let run = std::fs::read_to_string(sb.state().join(format!("helpers/{id}/run.json"))).unwrap();
    assert!(run.contains("\"account\":2"), "placed on the account with room: {run}");
}

/// The readings `sb`'s accounts directory holds once they read as
/// written at `since` or later, waited for up to `secs`.
fn fresh_since(sb: &Sandbox, since: i64, secs: u64) -> Readings {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    loop {
        let r = usage::read(&accounts(sb), marspot_accounts::Agent::Claude).unwrap();
        if let Some(r) = r.filter(|r| r.read_at >= since) {
            return r;
        }
        assert!(std::time::Instant::now() < until, "no fresh readings within {secs} s");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Readings of P1, open and a tenth used, that are due a pass at `now`.
fn stale(sb: &Sandbox, now: i64) {
    let read_at = now - usage::STALE_S - 60;
    let windows = vec![WindowReading { name: "week".into(), used: 0.1, resets_at: Some(now + 50 * 3600) }];
    let row = AccountUsage { profile: 1, label: "P1".into(), open: true, read_at, windows, refused_at: None, missed_at: None };
    accounts(sb).create().unwrap();
    usage::write(&accounts(sb), &Readings { agent: marspot_accounts::Agent::Claude, read_at, accounts: vec![row] }).unwrap();
}

/// With nothing else keeping them fresh, the library reads the usage
/// itself: at open the stale readings are read again through the
/// stand-in curl, once per account, and an automatic pick goes to the
/// account with room.  Opened again on fresh readings, it reads none.
#[test]
fn embed_reads_stale_readings_itself_and_a_pick_goes_where_there_is_room() {
    let sb = Sandbox::new();
    sb.login(1, 95, 10);
    sb.login(2, 10, 10);
    let now = marspot_accounts::unix_now();
    stale(&sb, now);

    let mut h = sb.host();
    let r = fresh_since(&sb, now, 15);
    let used: Vec<(u8, f64, bool)> = r.accounts.iter().map(|a| (a.profile, a.window("week").unwrap().used, a.open)).collect();
    assert_eq!(used, [(1, 0.95, true), (2, 0.1, true)]);
    assert_eq!(r.accounts[0].window("model:fable").map(|w| w.used), Some(0.1));
    let mut calls = sb.curl_calls();
    calls.sort();
    assert_eq!(calls, ["tok-1", "tok-2"], "one request per account");

    let a = h.cmd(&format!("start w1 {} auto 0 p", sb.work().display()));
    let id: u64 = a.strip_prefix("ok start ").unwrap_or_else(|| panic!("{a}")).trim().parse().unwrap();
    h.wait_state(id, "AwaitingInput", 20);
    assert_eq!(leases_of(&sb, id).iter().map(|l| l.profile).collect::<Vec<_>>(), [2]);

    h.kill9();
    let _h = sb.host();
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert_eq!(sb.curl_calls().len(), 2, "fresh readings are not read again");
    assert_eq!(fresh_since(&sb, now, 0).read_at, r.read_at);
}

/// A refused login is looked at again 20 s later; a host closed
/// meanwhile does not wait for that, and the refusal is kept for the
/// next pass.
#[test]
fn embed_close_does_not_wait_for_the_second_look_at_a_refused_login() {
    let sb = Sandbox::new();
    sb.login(1, 10, 10);
    std::fs::write(sb.dir.join("usage/tok-1.refused"), "").unwrap();
    let now = marspot_accounts::unix_now();
    stale(&sb, now);
    let mut h = sb.host();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while sb.curl_calls().is_empty() {
        assert!(std::time::Instant::now() < until, "P1 was not asked");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // into the wait
    std::thread::sleep(std::time::Duration::from_secs(1));
    let closing = std::time::Instant::now();
    h.cmd("close");
    assert!(closing.elapsed() < std::time::Duration::from_secs(8), "{:?}", closing.elapsed());
    assert_eq!(sb.curl_calls(), ["tok-1"], "no second look on the way out");
    let r = fresh_since(&sb, now, 0);
    assert!(r.accounts[0].open && r.accounts[0].refused_at.is_some_and(|at| at >= now), "{r:?}");
}
