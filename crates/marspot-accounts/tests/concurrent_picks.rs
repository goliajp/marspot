//! An app-side picker and a stand-in host share one accounts directory
//! and pick concurrently, each from its own process: at no moment does
//! an account hold more leases than its readings have room for, and
//! when one side is killed with SIGKILL the other's next pick finds its
//! leases dead and removes them.
//!
//! The two sides are this test binary run again with `child_picker`
//! selected and its role in the environment.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use marspot_accounts::lease;
use marspot_accounts::usage::{self, AccountUsage, Readings, WindowReading};
use marspot_accounts::{Agent, Choice, Dir, Error, FileLock, Holder, Spec, pick_locked, release};

const ROLE: &str = "MARSPOT_TEST_ACCOUNTS_ROLE";
const CAPS: &str = "MARSPOT_TEST_ACCOUNTS_CAPS";
const HOLD: &str = "MARSPOT_TEST_ACCOUNTS_HOLD";
const AWAIT: &str = "MARSPOT_TEST_ACCOUNTS_AWAIT";
const PICKS: usize = 100;
/// Leases a side keeps before it gives back its oldest: together the two
/// sides want more than the accounts have room for.
const KEEP: usize = 8;

fn readings(used: &[(u8, f64)]) -> Readings {
    let now = marspot_accounts::unix_now();
    let accounts = used
        .iter()
        .map(|(p, u)| AccountUsage {
            profile: *p,
            label: format!("P{p}"),
            open: true,
            read_at: now,
            windows: vec![WindowReading { name: "week".into(), used: *u, resets_at: Some(now + 90 * 3600) }],
            refused_at: None,
            missed_at: None,
        })
        .collect();
    Readings { agent: Agent::Claude, read_at: now, accounts }
}

const ACCOUNTS: [(u8, f64); 3] = [(1, 0.90), (2, 0.93), (3, 0.95)];

fn spec(holder: Holder) -> Spec {
    Spec { agent: Agent::Claude, model: None, choice: Choice::Auto, class: None, holder, pid: std::process::id() as i32, session: 0, until: None, among: None }
}

fn fresh(name: &str) -> Dir {
    let d = Dir::at(std::env::temp_dir().join(format!("marspot-accounts-acc7-{name}-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(d.root());
    d.create().unwrap();
    d
}

/// How many leases account `p` takes when it is the only one.
fn capacity(p: u8, used: f64) -> usize {
    let d = fresh(&format!("cap{p}"));
    usage::write(&d, &readings(&[(p, used)])).unwrap();
    let mut n = 0;
    while marspot_accounts::pick_account(&d, &spec(Holder::App)).is_ok() {
        n += 1;
        assert!(n < 1000, "account P{p} never fills");
    }
    let _ = std::fs::remove_dir_all(d.root());
    n
}

fn caps() -> Vec<(u8, usize)> {
    ACCOUNTS.iter().map(|(p, u)| (*p, capacity(*p, *u))).collect()
}

fn parse_caps(s: &str) -> Vec<(u8, usize)> {
    s.split(',').filter_map(|kv| kv.split_once(':')).map(|(p, n)| (p.parse().unwrap(), n.parse().unwrap())).collect()
}

/// The leases on each account, read while holding the pick lock: no one
/// can add one meanwhile, so a count over the cap is a real excess.
fn over_cap(d: &Dir, caps: &[(u8, usize)], _held: &FileLock) -> Option<String> {
    let live = lease::live(d, marspot_accounts::unix_now()).unwrap();
    caps.iter().find_map(|(p, cap)| {
        let n = live.iter().filter(|l| l.profile == *p).count();
        (n > *cap).then(|| format!("P{p} holds {n} leases, room for {cap}"))
    })
}

/// One side: `PICKS` picks, each checked under the lock it was made in.
#[test]
fn child_picker() {
    let Ok(role) = std::env::var(ROLE) else { return };
    let d = Dir::from_env().unwrap();
    let caps = parse_caps(&std::env::var(CAPS).unwrap());
    let holder = if role == "app" { Holder::App } else { Holder::Embed("stand-in".into()) };
    let mut held = VecDeque::new();
    let (mut placed, mut refused) = (0, 0);
    for _ in 0..PICKS {
        let lock = FileLock::pick(&d).unwrap();
        let now = marspot_accounts::unix_now();
        let leases = lease::sweep(&d, now, &lock).unwrap();
        match pick_locked(&d, &spec(holder.clone()), &leases, now, &lock) {
            Ok(l) => {
                placed += 1;
                held.push_back(l);
            }
            Err(Error::NoAccount { .. }) => refused += 1,
            Err(e) => panic!("{role}: {e}"),
        }
        if let Some(why) = over_cap(&d, &caps, &lock) {
            panic!("{role}: {why}");
        }
        drop(lock);
        if held.len() > KEEP || (refused > 0 && !held.is_empty() && placed % 3 == 0) {
            release(&d, &held.pop_front().unwrap()).unwrap();
        }
    }
    std::fs::write(d.root().join(format!("done-{role}")), format!("{placed} {refused} {}", held.len())).unwrap();
    // the leases are kept until the other side is done too: a side that
    // ran all its picks before the other started would otherwise leave
    // nothing for it to be refused by
    if let Ok(other) = std::env::var(AWAIT) {
        wait_for(&d.root().join(format!("done-{other}")), Duration::from_secs(120));
    }
    if std::env::var_os(HOLD).is_some() {
        std::thread::sleep(Duration::from_secs(600));
    }
}

fn spawn(d: &Dir, role: &str, caps: &str, hold: bool, other: Option<&str>) -> Child {
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", "child_picker", "--nocapture"]).env(ROLE, role).env(CAPS, caps).env(marspot_accounts::ENV_DIR, d.root());
    if hold {
        c.env(HOLD, "1");
    }
    if let Some(other) = other {
        c.env(AWAIT, other);
    }
    c.spawn().unwrap()
}

fn wait_for(path: &Path, limit: Duration) {
    let t = Instant::now();
    while !path.exists() {
        assert!(t.elapsed() < limit, "{} never appeared", path.display());
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn done(d: &Dir, role: &str) -> PathBuf {
    d.root().join(format!("done-{role}"))
}

#[test]
fn two_processes_never_overfill_an_account_and_a_killed_ones_leases_die() {
    if std::env::var_os(ROLE).is_some() {
        return;
    }
    let caps = caps();
    assert!(caps.iter().all(|(_, n)| *n > 0), "{caps:?}");
    let room: usize = caps.iter().map(|c| c.1).sum();
    assert!(2 * KEEP > room, "the two sides must want more than there is: {caps:?}");
    let caps_s = caps.iter().map(|(p, n)| format!("{p}:{n}")).collect::<Vec<_>>().join(",");
    let d = fresh("shared");
    usage::write(&d, &readings(&ACCOUNTS)).unwrap();

    let mut app = spawn(&d, "app", &caps_s, false, Some("embed"));
    let mut host = spawn(&d, "embed", &caps_s, false, Some("app"));
    let mut samples = 0;
    while !(done(&d, "app").exists() && done(&d, "embed").exists()) {
        let lock = FileLock::pick(&d).unwrap();
        assert_eq!(over_cap(&d, &caps, &lock), None);
        samples += 1;
        drop(lock);
        if app.try_wait().unwrap().is_some_and(|s| !s.success()) || host.try_wait().unwrap().is_some_and(|s| !s.success()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(app.wait().unwrap().success(), "the app side failed");
    assert!(host.wait().unwrap().success(), "the host side failed");
    let mut refused = 0;
    for role in ["app", "embed"] {
        let s = std::fs::read_to_string(done(&d, role)).unwrap();
        let n: Vec<usize> = s.split(' ').map(|x| x.parse().unwrap()).collect();
        assert_eq!(n[0] + n[1], PICKS, "{role}: {s}");
        assert!(n[0] > 0, "{role} never placed: {s}");
        refused += n[1];
    }
    // the accounts did fill: the cap was reached, not just never approached
    assert!(refused > 0);
    assert!(samples > 0);

    // the host keeps its leases and is killed with SIGKILL
    let mut host = spawn(&d, "embed-held", &caps_s, true, None);
    wait_for(&done(&d, "embed-held"), Duration::from_secs(60));
    let held: Vec<String> = lease::read_all(&d).unwrap().into_iter().map(|(n, _)| n).filter(|n| n.starts_with("embed.stand-in-")).collect();
    assert!(!held.is_empty());
    host.kill().unwrap();
    host.wait().unwrap();
    // the app side's next pick sees them dead and removes them
    let lock = FileLock::pick(&d).unwrap();
    let now = marspot_accounts::unix_now();
    let leases = lease::sweep(&d, now, &lock).unwrap();
    assert!(leases.iter().all(|l| !held.contains(&l.name)));
    let _ = pick_locked(&d, &spec(Holder::App), &leases, now, &lock);
    drop(lock);
    let left: Vec<String> = lease::read_all(&d).unwrap().into_iter().map(|(n, _)| n).collect();
    assert!(held.iter().all(|h| !left.contains(h)), "dead leases left: {left:?}");
    let _ = std::fs::remove_dir_all(d.root());
}
