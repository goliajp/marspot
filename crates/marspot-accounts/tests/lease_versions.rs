//! Lease files across builds: frozen files of format 1, as the first
//! build wrote them and as a later build of the same format does, and
//! one of a newer format, read by this build; and what this build
//! writes, checked against what a reader of the first format needs.

use marspot_accounts::lease::{self, Parsed};
use marspot_accounts::usage::{self, AccountUsage, Readings, WindowReading};
use marspot_accounts::{Agent, Choice, Dir, Error, Holder, Lease, ModelClass, Spec};
use marspot_json::Value;

fn fixture(name: &str) -> String {
    std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)).unwrap()
}

fn lease_of(name: &str) -> Lease {
    match lease::parse(&fixture(name)) {
        Parsed::Lease(l) => l,
        other => panic!("{name}: {other:?}"),
    }
}

#[test]
fn the_first_builds_lease_reads() {
    let l = lease_of("lease-v1.lease");
    assert_eq!((l.agent, l.profile, l.class, l.session), (Agent::Claude, 2, ModelClass::Plain, 17));
    assert_eq!((l.model, l.until), (None, None));
    assert_eq!(l.holder, Holder::Embed("sample-host".into()));
}

#[test]
fn a_later_build_of_the_same_format_reads_its_unknown_fields_skipped() {
    let l = lease_of("lease-v1-later.lease");
    assert_eq!((l.profile, l.class, l.until), (3, ModelClass::Restricted, Some(1_795_000_901)));
    assert_eq!(l.model.as_deref(), Some("fable-5-2"));
    assert_eq!(l.holder, Holder::App);
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Num(_) => "num",
        Value::Str(_) => "str",
        Value::Arr(_) => "arr",
        Value::Obj(_) => "obj",
    }
}

/// A reader of the first format needs every field its own file had,
/// of the same kind, and `v` within what it reads.
#[test]
fn what_this_build_writes_has_all_the_first_build_reads() {
    let first = marspot_json::parse(&fixture("lease-v1.lease")).unwrap();
    let Value::Obj(first) = first else { panic!() };
    let me = std::process::id() as i32;
    let ours = Lease {
        agent: Agent::Claude,
        profile: 1,
        class: ModelClass::Restricted,
        model: Some("fable-5-2".into()),
        rate: 0.0067,
        pid: me,
        proc_start: marspot_accounts::lstart(me).unwrap(),
        holder: Holder::Embed("h".into()),
        session: 3,
        at: 1,
        until: Some(2),
        hours: None,
        name: String::new(),
    };
    let written = marspot_json::parse(&ours.to_json()).unwrap();
    for (k, v) in &first {
        let got = written.get(k).unwrap_or_else(|| panic!("{k} missing"));
        assert_eq!(kind(got), kind(v), "{k}");
    }
    assert_eq!(written.get("v"), Some(&Value::Num(1.0)));
    assert_eq!(marspot_accounts::lease::V.0, 1, "format 1 still read");
}

fn dir(name: &str) -> Dir {
    let d = Dir::at(std::env::temp_dir().join(format!("marspot-accounts-ver-{name}-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(d.root());
    d.create().unwrap();
    d
}

#[test]
fn a_newer_format_stops_every_pick_and_is_left_for_its_writer() {
    assert_eq!(lease::parse(&fixture("lease-v2.lease")), Parsed::Newer(2));
    let d = dir("newer");
    let now = marspot_accounts::unix_now();
    let w = WindowReading { name: "week".into(), used: 0.1, resets_at: Some(now + 3600) };
    let acct = AccountUsage { profile: 1, label: "P1".into(), open: true, read_at: now, windows: vec![w], refused_at: None, missed_at: None };
    usage::write(&d, &Readings { agent: Agent::Claude, read_at: now, accounts: vec![acct] }).unwrap();
    std::fs::write(d.leases().join("embed.other-1-1-0.lease"), fixture("lease-v2.lease")).unwrap();
    let me = std::process::id() as i32;
    for choice in [Choice::Auto, Choice::Profile(1), Choice::Keep(1)] {
        let s = Spec { agent: Agent::Claude, model: None, choice, class: None, holder: Holder::App, pid: me, session: 1, until: None, among: None };
        let e = marspot_accounts::pick_account(&d, &s).unwrap_err();
        assert!(matches!(e, Error::Version { theirs: 2, ours: (1, 1), .. }), "{choice:?}: {e}");
    }
    assert!(d.leases().join("embed.other-1-1-0.lease").exists());
    assert_eq!(lease::read_all(&d).unwrap().len(), 1, "nothing was written");
    let _ = std::fs::remove_dir_all(d.root());
}
