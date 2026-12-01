//! A hosted session's lease in the shared accounts directory: written
//! at its start and held by its session process, kept through a host
//! killed or a session process started again, given back at its end;
//! a named account without room, and a lease of a newer format, refuse
//! a start before anything runs.

mod support;

use marspot_accounts::usage::{self, AccountUsage, Readings, WindowReading};
use marspot_accounts::{Dir, Holder, Lease, lease};
use support::{HOST, Sandbox, alive, kill9};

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
    kill9(l3);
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

/// What a start sees today with no fresh readings: the embedded
/// library does not read usage itself, so a pick has nothing to choose
/// by until the app writes readings, while a named account is not
/// refused for want of them.
#[test]
fn embed_without_fresh_readings_a_pick_finds_no_account_and_a_named_one_starts() {
    let sb = Sandbox::new();
    let mut h = sb.host();
    let none = h.cmd(&format!("start w1 {} auto 0 p", sb.work().display()));
    assert!(none.starts_with("err start no Claude account"), "no readings at all: {none}");

    let now = marspot_accounts::unix_now();
    let stale = AccountUsage {
        profile: 1,
        label: "P1".into(),
        open: true,
        read_at: now - usage::STALE_S - 60,
        windows: vec![WindowReading { name: "week".into(), used: 0.1, resets_at: Some(now + 50 * 3600) }],
    };
    accounts(&sb).create().unwrap();
    let r = Readings { agent: marspot_accounts::Agent::Claude, read_at: stale.read_at, accounts: vec![stale] };
    usage::write(&accounts(&sb), &r).unwrap();
    let old = h.cmd(&format!("start w2 {} auto 0 p", sb.work().display()));
    assert!(old.starts_with("err start no Claude account"), "a stale reading: {old}");
    assert!(sb.logged("start").is_empty(), "no agent was started");

    let id = h.start(&sb, "w3");
    h.wait_state(id, "AwaitingInput", 20);
    assert_eq!(leases_of(&sb, id).iter().map(|l| l.profile).collect::<Vec<_>>(), [1]);
}
