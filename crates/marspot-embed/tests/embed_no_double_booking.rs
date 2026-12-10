//! Acceptance 7: an app-side picker and a host share one accounts
//! directory and each pick 100 times, interleaved; at no moment does an
//! account hold more leases than its readings have room for.  Killed
//! with SIGKILL, the app side's leases are found dead and removed by
//! the host's next pick; the host's survive the host (its session
//! processes hold them) and die with those processes.
//!
//! The host is the example host with real session processes and the
//! stand-in agent.  The app side is this test binary run again with
//! `child_app_picker` selected: a process of its own picking as the app
//! (`Holder::App`) under the same lock and placement.
//!
//! The two sides go in rounds, and which side picks first alternates so
//! that both sides' refusals are exercised whatever the load.  In even
//! rounds the app side takes the lock and reads the leases, the host then
//! sends its start, and the app side keeps the lock for `HOLD` more before
//! it writes its pick and lets go: the host's pick, made early in its
//! start, has to wait on the lock.  Were the lock not exclusive, both
//! sides would pick from the same leases, take the same last place, and
//! the watcher would see the account overfilled.  In odd rounds the
//! host's start completes before the app side picks.  Each side gives
//! back only after both picks of the round, and the host starts the next
//! round only after the app side finished this one, so neither side can
//! run ahead of the other.

mod support;

use std::collections::VecDeque;
use std::path::Path;
use std::process::{Child, Command};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use marspot_accounts::usage::{self, AccountUsage, Readings, WindowReading};
use marspot_accounts::{Agent, Choice, Dir, Error, FileLock, Holder, Spec, lease, pick_locked, release};
use support::{Sandbox, kill9};

const PICKS: usize = 100;
/// Leases each side keeps before giving back its oldest: together they
/// want more than the accounts have room for.
const KEEP: usize = 4;
const ACCOUNTS: [(u8, f64); 3] = [(1, 0.95), (2, 0.96), (3, 0.97)];
const ROLE: &str = "MARSPOT_TEST_EMBED_APP_SIDE";
/// How long the app side keeps the lock in an even round after the
/// host's start went out: long enough for the host's pick to reach it.
const HOLD: Duration = Duration::from_millis(100);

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

fn spec() -> Spec {
    Spec { agent: Agent::Claude, model: None, choice: Choice::Auto, class: None, holder: Holder::App, pid: std::process::id() as i32, session: 0, until: None, among: None }
}

/// How many leases account `p` takes alone.
fn room(base: &Path, p: u8, used: f64) -> usize {
    let d = Dir::at(base.join(format!("room-{p}")));
    d.create().unwrap();
    usage::write(&d, &readings(&[(p, used)])).unwrap();
    let mut n = 0;
    while marspot_accounts::pick_account(&d, &spec()).is_ok() {
        n += 1;
        assert!(n < 1000);
    }
    n
}

fn wait_for(limit: Duration, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < limit, "not within {limit:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn nanos() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
}

/// The round number `side` last wrote: `host-round` is the round the
/// host has opened, `app-locked` the round the app side holds the lock
/// for, `host-sent` the round whose start the host has sent, `host-done`
/// the rounds the host finished and `app-progress` those the app side
/// finished.
fn progress(d: &Dir, side: &str) -> usize {
    std::fs::read_to_string(d.root().join(side)).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

/// The app side: in round `i`, pick under the lock (in even rounds
/// reading the leases, then holding the lock for `HOLD` after the host's
/// start is in flight before writing), give back once the host finished
/// the round, report the round done; then hold its leases until killed.
/// Each round's time under the lock goes to `app-picks`.
#[test]
fn child_app_picker() {
    if std::env::var_os(ROLE).is_none() {
        return;
    }
    let d = Dir::from_env().unwrap();
    let mut held = VecDeque::new();
    let (mut placed, mut refused) = (0, 0);
    let mut windows = String::new();
    for i in 0..PICKS {
        wait_for(Duration::from_secs(300), || progress(&d, "host-round") > i);
        let lock = FileLock::pick(&d).unwrap();
        let t0 = nanos();
        let now = marspot_accounts::unix_now();
        let leases = lease::sweep(&d, now, &lock).unwrap();
        if i % 2 == 0 {
            std::fs::write(d.root().join("app-locked"), (i + 1).to_string()).unwrap();
            wait_for(Duration::from_secs(300), || progress(&d, "host-sent") > i);
            std::thread::sleep(HOLD);
        }
        match pick_locked(&d, &spec(), &leases, now, &lock) {
            Ok(l) => {
                placed += 1;
                held.push_back(l);
            }
            Err(Error::NoAccount { .. }) => refused += 1,
            Err(e) => panic!("app side: {e}"),
        }
        let t1 = nanos();
        drop(lock);
        windows.push_str(&format!("{t0} {t1}\n"));
        wait_for(Duration::from_secs(300), || progress(&d, "host-done") > i);
        if held.len() > KEEP || (refused > 0 && i % 2 == 0 && !held.is_empty()) {
            release(&d, &held.pop_front().unwrap()).unwrap();
        }
        std::fs::write(d.root().join("app-progress"), (i + 1).to_string()).unwrap();
    }
    std::fs::write(d.root().join("app-picks"), windows).unwrap();
    std::fs::write(d.root().join("app-done"), format!("{placed} {refused}")).unwrap();
    std::thread::sleep(Duration::from_secs(600));
}

/// Count the leases on each account under the lock until told to stop:
/// the most seen on each, and how many looks.
fn observe(d: Dir, stop: Arc<AtomicBool>) -> std::thread::JoinHandle<(Vec<usize>, usize)> {
    std::thread::spawn(move || {
        let mut most = vec![0; ACCOUNTS.len()];
        let mut looks = 0;
        while !stop.load(Ordering::Acquire) {
            let lock = FileLock::pick(&d).unwrap();
            let live = lease::live(&d, marspot_accounts::unix_now()).unwrap();
            drop(lock);
            for (i, (p, _)) in ACCOUNTS.iter().enumerate() {
                most[i] = most[i].max(live.iter().filter(|l| l.profile == *p).count());
            }
            looks += 1;
            std::thread::sleep(Duration::from_millis(3));
        }
        (most, looks)
    })
}

/// The stand-in app, killed by its pid when dropped: a failed assertion
/// must not leave it sleeping out its 600 s.
struct App(Child);

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn_app(d: &Dir) -> App {
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", "child_app_picker", "--nocapture"]).env(ROLE, "1").env(marspot_accounts::ENV_DIR, d.root());
    App(c.spawn().unwrap())
}

#[test]
fn embed_app_and_host_never_overfill_an_account_and_dead_leases_are_removed() {
    if std::env::var_os(ROLE).is_some() {
        return;
    }
    let sb = Sandbox::new();
    for p in 1..=3 {
        std::fs::create_dir_all(sb.dir.join(format!("home/.claude-profile-{p}"))).unwrap();
    }
    let rooms: Vec<usize> = ACCOUNTS.iter().map(|(p, u)| room(&sb.dir, *p, *u)).collect();
    assert!(2 * KEEP > rooms.iter().sum::<usize>(), "the two sides want more than there is: {rooms:?}");
    let d = Dir::at(sb.dir.join("accounts"));
    d.create().unwrap();
    usage::write(&d, &readings(&ACCOUNTS)).unwrap();

    let stop = Arc::new(AtomicBool::new(false));
    let watcher = observe(d.clone(), Arc::clone(&stop));
    let mut app = spawn_app(&d);
    let mut h = sb.host();
    let mut mine: VecDeque<u64> = VecDeque::new();
    let (mut placed, mut refused) = (0, 0);
    let mut host_windows = Vec::with_capacity(PICKS);
    let mut host_took = Vec::with_capacity(PICKS);
    let app_alive = |app: &mut App| assert!(app.0.try_wait().unwrap().is_none(), "the app side exited");
    for i in 0..PICKS {
        // without this wait a slow-starting app side picks only after the
        // host is done, and the host alone never fills the accounts
        wait_for(Duration::from_secs(300), || {
            app_alive(&mut app);
            progress(&d, "app-progress") >= i
        });
        let app_first = i % 2 == 0;
        if app_first {
            std::fs::write(d.root().join("host-round"), (i + 1).to_string()).unwrap();
            wait_for(Duration::from_secs(300), || {
                app_alive(&mut app);
                progress(&d, "app-locked") > i
            });
        }
        let t0 = nanos();
        let started = Instant::now();
        if app_first {
            std::fs::write(d.root().join("host-sent"), (i + 1).to_string()).unwrap();
        }
        let a = h.cmd(&format!("start s{i} {} auto 0 p", sb.work().display()));
        match a.strip_prefix("ok start ") {
            Some(id) => {
                placed += 1;
                mine.push_back(id.trim().parse().unwrap());
            }
            None if a.starts_with("err start no Claude account") => refused += 1,
            None => panic!("{a}"),
        }
        host_windows.push((t0, nanos()));
        host_took.push(started.elapsed());
        if mine.len() > KEEP || (refused > 0 && i % 2 == 1 && !mine.is_empty()) {
            let id = mine.pop_front().unwrap();
            assert!(h.cmd(&format!("end {id}")).starts_with("ok end"));
        }
        std::fs::write(d.root().join("host-done"), (i + 1).to_string()).unwrap();
        if !app_first {
            std::fs::write(d.root().join("host-round"), (i + 1).to_string()).unwrap();
        }
    }
    wait_for(Duration::from_secs(120), || {
        app_alive(&mut app);
        d.root().join("app-done").exists()
    });
    stop.store(true, Ordering::Release);
    let (most, looks) = watcher.join().unwrap();
    let app_done = std::fs::read_to_string(d.root().join("app-done")).unwrap();
    let (app_placed, app_refused): (usize, usize) = app_done.split_once(' ').map(|(p, r)| (p.parse().unwrap(), r.trim().parse().unwrap())).unwrap();
    let app_windows = std::fs::read_to_string(d.root().join("app-picks")).unwrap();
    let overlapped = app_windows
        .lines()
        .zip(&host_windows)
        .filter(|(l, (h0, h1))| {
            let (a0, a1) = l.split_once(' ').unwrap();
            a0.parse::<u128>().unwrap() <= *h1 && a1.parse::<u128>().unwrap() >= *h0
        })
        .count();
    // the host's start went out before the app side's hold began, so with
    // an exclusive lock it cannot return before the app side let go
    let early: Vec<usize> = app_windows
        .lines()
        .zip(&host_windows)
        .enumerate()
        .filter(|(i, (l, (_, h1)))| i % 2 == 0 && l.split_once(' ').unwrap().1.parse::<u128>().unwrap() > *h1)
        .map(|(i, _)| i)
        .collect();
    let shortest = host_took.iter().step_by(2).min().unwrap().as_millis();
    eprintln!("acceptance-7: rooms {rooms:?}, most leases seen {most:?} in {looks} looks; host placed {placed} refused {refused}; app placed {app_placed} refused {app_refused}; in {overlapped} of {PICKS} rounds the app side held the lock while the host's start was in flight; shortest even-round host start {shortest} ms");
    for (i, (m, r)) in most.iter().zip(&rooms).enumerate() {
        assert!(m <= r, "P{} held {m} leases, room for {r}", ACCOUNTS[i].0);
    }
    assert!(looks > 0 && placed > 0 && refused > 0, "the accounts filled and the host was refused");
    assert!(app_placed > 0 && app_refused > 0, "the accounts filled and the app side was refused");
    assert!(early.is_empty(), "the host's start returned while the app side held the lock in rounds {early:?}");
    assert!(shortest >= HOLD.as_millis(), "an even-round host start took {shortest} ms, under the app side's hold");
    assert!(overlapped >= PICKS / 2, "the app side held the lock while the host's start was in flight in only {overlapped} of {PICKS} rounds");

    // the app side is killed: the host's next pick removes its leases
    let app_pid = app.0.id() as i32;
    let app_leases = |d: &Dir| lease::read_all(d).unwrap().into_iter().filter(|(n, _)| n.starts_with(&format!("app-{app_pid}-"))).count();
    assert!(app_leases(&d) > 0);
    app.0.kill().unwrap();
    app.0.wait().unwrap();
    if let Some(id) = mine.pop_front() {
        assert!(h.cmd(&format!("end {id}")).starts_with("ok end"));
    }
    let a = h.cmd(&format!("start last {} auto 0 p", sb.work().display()));
    assert!(a.starts_with("ok start"), "{a}");
    mine.push_back(a["ok start ".len()..].trim().parse().unwrap());
    assert_eq!(app_leases(&d), 0, "the dead app side's leases are gone");

    // the host is killed: its sessions hold their leases until their
    // processes die, then the app side's next pick removes them
    let l3s: Vec<i32> = mine.iter().map(|id| sb.l3_pid(*id)).collect();
    h.kill9();
    let counting = |d: &Dir| lease::live(d, marspot_accounts::unix_now()).unwrap().iter().filter(|l| l3s.contains(&l.pid)).count();
    assert_eq!(counting(&d), l3s.len(), "the host's leases outlive the host");
    for p in &l3s {
        kill9(*p);
    }
    wait_for(Duration::from_secs(10), || l3s.iter().all(|p| !support::alive(*p)));
    let lock = FileLock::pick(&d).unwrap();
    let now = marspot_accounts::unix_now();
    let leases = lease::sweep(&d, now, &lock).unwrap();
    pick_locked(&d, &spec(), &leases, now, &lock).unwrap();
    drop(lock);
    let left = lease::read_all(&d).unwrap();
    assert!(left.iter().all(|(n, _)| !n.starts_with("embed.")), "dead host leases left: {left:?}");
    eprintln!("acceptance-7: app side killed, {} host leases outlived the host and went with their processes", l3s.len());
}
