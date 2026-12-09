use super::*;
use crate::lease::tests::temp_dir;
use crate::usage::{AccountUsage, Readings, WindowReading};

fn me() -> i32 {
    std::process::id() as i32
}

fn w(name: &str, used: f64) -> WindowReading {
    WindowReading { name: name.into(), used, resets_at: Some(crate::unix_now() + 100 * 3600) }
}

fn account(profile: u8, week: f64, fable: Option<f64>, read_at: i64) -> AccountUsage {
    let mut windows = vec![w("week", week)];
    windows.extend(fable.map(|f| w("model:fable-5-2", f)));
    AccountUsage { profile, label: format!("P{profile}"), open: true, read_at, windows, refused_at: None, missed_at: None }
}

fn readings(accounts: Vec<AccountUsage>) -> Readings {
    Readings { agent: Agent::Claude, read_at: crate::unix_now(), accounts }
}

fn spec(holder: Holder, model: Option<&str>) -> Spec {
    Spec { agent: Agent::Claude, model: model.map(Into::into), choice: Choice::Auto, class: None, holder, pid: me(), session: 1, until: None, among: None }
}

#[test]
fn a_pick_writes_a_lease_on_the_account_with_room() {
    let d = temp_dir("pick-room");
    let now = crate::unix_now();
    usage::write(&d, &readings(vec![account(1, 0.999, Some(0.0), now), account(2, 0.10, Some(0.0), now)])).unwrap();
    let l = pick_account(&d, &spec(Holder::App, None)).unwrap();
    assert_eq!((l.profile, l.class, l.pid), (2, ModelClass::Plain, me()));
    assert_eq!(lease::live(&d, now).unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(d.root());
}

#[test]
fn a_named_model_is_never_swapped_and_no_account_says_why() {
    let d = temp_dir("pick-model");
    let now = crate::unix_now();
    usage::write(&d, &readings(vec![account(1, 0.2, Some(1.0), now), account(2, 0.3, Some(1.0), now)])).unwrap();
    let e = pick_account(&d, &spec(Holder::Embed("h".into()), Some("fable-5-2"))).unwrap_err();
    let Error::NoAccount { model, per_account, .. } = &e else { panic!("{e}") };
    assert_eq!(model.as_deref(), Some("fable-5-2"));
    assert_eq!(per_account.len(), 2);
    assert!(per_account.iter().all(|a| a.recovers_at.is_some() && a.windows.iter().any(|w| w.name == "model:fable-5-2")));
    assert!(lease::live(&d, now).unwrap().is_empty());
    // a plain model still has room there
    assert!(pick_account(&d, &spec(Holder::App, Some("other"))).is_ok());
    let _ = std::fs::remove_dir_all(d.root());
}

#[test]
fn a_stale_account_is_not_picked() {
    let d = temp_dir("pick-stale");
    let now = crate::unix_now();
    usage::write(&d, &readings(vec![account(1, 0.0, None, now - usage::STALE_S - 1), account(2, 0.9, None, now)])).unwrap();
    assert_eq!(pick_account(&d, &spec(Holder::App, None)).unwrap().profile, 2);
    usage::write(&d, &readings(vec![account(1, 0.0, None, now - usage::STALE_S - 1)])).unwrap();
    let Err(Error::NoAccount { per_account, .. }) = pick_account(&d, &spec(Holder::App, None)) else { panic!() };
    assert!(per_account[0].stale);
    let _ = std::fs::remove_dir_all(d.root());
}

#[test]
fn other_leases_count_as_placed_load() {
    let d = temp_dir("pick-load");
    let now = crate::unix_now();
    usage::write(&d, &readings(vec![account(1, 0.5, None, now), account(2, 0.5, None, now)])).unwrap();
    let mut on = [0u32; 3];
    for _ in 0..8 {
        on[pick_account(&d, &spec(Holder::App, None)).unwrap().profile as usize] += 1;
    }
    // equal accounts: the leases spread the batch rather than stacking it
    assert!(on[1] > 0 && on[2] > 0, "{on:?}");
    let leases = lease::live(&d, now).unwrap();
    assert_eq!(placed_of(Agent::Claude, &leases).iter().map(|p| p.2).sum::<u32>(), 8);
    assert!(placed_of(Agent::Codex, &leases).is_empty());
    let _ = std::fs::remove_dir_all(d.root());
}

#[test]
fn an_asked_profile_is_leased_as_asked_and_moves_keep_one_lease() {
    let d = temp_dir("pick-asked");
    let s = Spec { choice: Choice::Profile(7), ..spec(Holder::Embed("h".into()), None) };
    let l = pick_account(&d, &s).unwrap();
    assert_eq!(l.profile, 7);
    let moved = replace(&d, &l, 4).unwrap();
    let now = crate::unix_now();
    let live = lease::live(&d, now).unwrap();
    assert_eq!(live.len(), 1);
    assert_eq!((live[0].profile, live[0].session), (4, 1));
    release(&d, &moved).unwrap();
    assert!(lease::live(&d, now).unwrap().is_empty());
    let day = std::fs::read_to_string(d.facts().join(format!("claude-{}.log", crate::facts::day(now)))).unwrap();
    let kinds: Vec<&str> = day.lines().map(|l| if l.contains("\"placed\"") { "placed" } else if l.contains("\"moved\"") { "moved" } else { "released" }).collect();
    assert_eq!(kinds, ["placed", "moved", "released"]);
    let _ = std::fs::remove_dir_all(d.root());
}

#[test]
fn a_holder_that_is_gone_gets_no_lease() {
    let d = temp_dir("pick-gone");
    let s = Spec { choice: Choice::Profile(1), pid: i32::MAX - 7, ..spec(Holder::App, None) };
    assert!(matches!(pick_account(&d, &s), Err(Error::Io(_))));
    let _ = std::fs::remove_dir_all(d.root());
}

#[test]
fn an_asked_profile_with_no_room_is_refused_and_a_kept_one_is_not() {
    let d = temp_dir("pick-asked-full");
    let now = crate::unix_now();
    usage::write(&d, &readings(vec![account(1, 0.9995, None, now), account(2, 0.1, None, now)])).unwrap();
    let asked = |c| Spec { choice: c, ..spec(Holder::Embed("h".into()), None) };
    let Err(Error::NoAccount { per_account, .. }) = pick_account(&d, &asked(Choice::Profile(1))) else { panic!("P1 has no room") };
    assert_eq!(per_account.iter().map(|a| a.profile).collect::<Vec<_>>(), [1, 2]);
    assert_eq!(pick_account(&d, &asked(Choice::Profile(2))).unwrap().profile, 2);
    // a profile the readings do not list says nothing against it
    assert_eq!(pick_account(&d, &asked(Choice::Profile(9))).unwrap().profile, 9);
    // a session already on P1 keeps it
    assert_eq!(pick_account(&d, &asked(Choice::Keep(1))).unwrap().profile, 1);
    // a stale reading does not refuse a named profile
    usage::write(&d, &readings(vec![account(1, 0.9995, None, now - usage::STALE_S - 1)])).unwrap();
    assert_eq!(pick_account(&d, &asked(Choice::Profile(1))).unwrap().profile, 1);
    let _ = std::fs::remove_dir_all(d.root());
}

#[test]
fn a_lease_handed_to_another_process_lives_with_it_and_a_session_gives_all_back() {
    let d = temp_dir("pick-rehold");
    let mut child = std::process::Command::new("/bin/sleep").arg("30").spawn().unwrap();
    let pid = child.id() as i32;
    let host = Holder::Embed("h".into());
    let s = Spec { choice: Choice::Profile(4), session: 5, ..spec(host.clone(), None) };
    let l = pick_account(&d, &s).unwrap();
    let held = rehold(&d, &l, pid).unwrap();
    let now = crate::unix_now();
    let on = lease::live(&d, now).unwrap();
    assert_eq!(on.iter().map(|l| (l.pid, l.profile, l.session)).collect::<Vec<_>>(), [(pid, 4, 5)]);
    assert_eq!(held.proc_start, crate::lstart(pid).unwrap());
    // another session of the same holder is not touched, nor the same
    // session number held by another process of that holder
    pick_account(&d, &Spec { session: 6, ..s.clone() }).unwrap();
    let mut other = std::process::Command::new("/bin/sleep").arg("30").spawn().unwrap();
    rehold(&d, &pick_account(&d, &s).unwrap(), other.id() as i32).unwrap();
    assert_eq!(release_session(&d, &host, 5, &[std::process::id() as i32, pid]).unwrap(), 1);
    let mut left: Vec<_> = lease::live(&d, now).unwrap().iter().map(|l| (l.session, l.pid)).collect();
    left.sort();
    assert_eq!(left, [(5, other.id() as i32), (6, std::process::id() as i32)]);
    for c in [&mut child, &mut other] {
        c.kill().unwrap();
        c.wait().unwrap();
    }
    let _ = std::fs::remove_dir_all(d.root());
}

/// A lease of work of a known length takes what it uses in that length
/// off the account, not its rate over the whole horizon, and is held,
/// not counted as a session.
#[test]
fn a_lease_of_known_length_uses_only_its_own_length() {
    let now = crate::unix_now();
    // room for one more session's two hours and a half-hour run, not a second session
    let q = scene::quant(Agent::Claude, &account(1, 1.0 - RHO0 * 2.7, None, now), None, now);
    let open = Lease { hours: None, profile: 1, class: ModelClass::Plain, rate: RHO0, ..lease::tests::sample(me()) };
    let run = Lease { hours: Some(0.5), ..open.clone() };
    assert!(!fits(&q, ModelClass::Plain, Agent::Claude, std::slice::from_ref(&open)));
    assert!(fits(&q, ModelClass::Plain, Agent::Claude, std::slice::from_ref(&run)));
    let both = [open, run];
    assert_eq!(sessions_of(Agent::Claude, &both), vec![(1, ModelClass::Plain, 1)]);
    assert_eq!(placed_of(Agent::Claude, &both), vec![(1, ModelClass::Plain, 2)]);
    let held = held_of(Agent::Claude, &both);
    assert!(held.len() == 1 && (held[0].2 - RHO0 * 0.5).abs() < 1e-12, "{held:?}");
}
