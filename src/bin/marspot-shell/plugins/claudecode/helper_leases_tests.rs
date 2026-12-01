use std::process::{Child, Command};
use std::time::{Duration, Instant};

use marspot_accounts::{Agent, Holder, Lease, lease};

use super::super::{Placed, Pool, placed};
use super::*;

/// A live process other than this one, to hold a lease.
struct Other(Child);

impl Other {
    fn start() -> Other {
        Other(Command::new("/bin/sleep").arg("60").spawn().unwrap())
    }

    fn pid(&self) -> i32 {
        self.0.id() as i32
    }

    fn kill(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for Other {
    fn drop(&mut self) {
        self.kill();
    }
}

fn host_lease(pid: i32, profile: u8, class: Class) -> Lease {
    Lease {
        agent: Agent::Claude,
        profile,
        class,
        model: None,
        rate: RHO0,
        pid,
        proc_start: marspot_accounts::lstart(pid).unwrap(),
        holder: Holder::Embed("stand-in".into()),
        session: 9,
        at: marspot_accounts::unix_now(),
        until: None,
        name: String::new(),
    }
}

fn until(what: &str, f: impl Fn() -> bool) {
    until_within(Duration::from_secs(5), what, f);
}

fn until_within(limit: Duration, what: &str, f: impl Fn() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < limit, "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The accounts of this process's leases of `agent`, session `session`.
fn mine(agent: Agent, session: u64) -> Vec<u8> {
    let mut out: Vec<u8> =
        lease::live(dir().unwrap(), marspot_accounts::unix_now()).unwrap().iter().filter(|l| l.pid == me() && l.agent == agent && l.session == session).map(|l| l.profile).collect();
    out.sort_unstable();
    out
}

/// Two helper starts under one hold of the lock, while the writer
/// thread already waits for it with both changes pending: the starts'
/// leases are on disk before the lock is let go, and the writer's pass
/// after it leaves them as they are.
#[test]
fn the_writer_waiting_on_a_picks_lock_neither_loses_nor_undoes_its_leases() {
    let lock = pick_lock().unwrap().unwrap();
    let at = marspot_accounts::unix_now();
    let passes = writer::hooks::passes();
    placed(Pool::Kimi, |p| p.note(2, Class::Plain, at));
    until("the writer to wait for the lock", writer::hooks::is_waiting);
    placed(Pool::Kimi, |p| p.note(3, Class::Plain, at));
    flush(Pool::Kimi, &lock);
    assert_eq!(mine(Agent::Kimi, 0), vec![2, 3], "written before the lock is let go");
    drop(lock);
    until("the writer's pass", || writer::hooks::passes() > passes);
    assert_eq!(mine(Agent::Kimi, 0), vec![2, 3], "and left as they are");
}

/// A move the writer could not write for want of the lock stays
/// pending and is written with the next change.
#[test]
fn a_move_kept_from_the_lock_is_written_with_the_next_change() {
    let lock = pick_lock().unwrap().unwrap();
    let now = marspot_accounts::unix_now();
    moved(58, 4, Class::Plain, now);
    until("the writer to wait for the lock", writer::hooks::is_waiting);
    until_within(Duration::from_secs(15), "the writer to give up the wait", || !writer::hooks::is_waiting());
    drop(lock);
    assert!(mine(Agent::Claude, 58).is_empty());
    refused(59, 1, "refused fable".into(), now);
    until("the kept move's lease", || mine(Agent::Claude, 58) == vec![4]);
}

/// A move kept from the lock reaches the disk with no further change:
/// the writer tries again on its own after `RETRY`.
#[test]
fn a_move_kept_from_the_lock_is_written_without_another_change() {
    let lock = pick_lock().unwrap().unwrap();
    moved(62, 3, Class::Plain, marspot_accounts::unix_now());
    until("the writer to wait for the lock", writer::hooks::is_waiting);
    until_within(Duration::from_secs(15), "the writer to give up the wait", || !writer::hooks::is_waiting());
    let gave_up = Instant::now();
    drop(lock);
    assert!(mine(Agent::Claude, 62).is_empty());
    until_within(Duration::from_secs(20), "the retried move's lease", || mine(Agent::Claude, 62) == vec![3]);
    assert!(gave_up.elapsed() >= Duration::from_secs(4), "tried again on the timer, not at once");
}

/// The producers, called on the main loop, never make the directory:
/// the writer's thread does.
#[test]
fn the_directory_is_made_on_the_writers_thread() {
    moved(61, 2, Class::Plain, marspot_accounts::unix_now());
    until("the directory to be made", || MADE_ON.get().is_some());
    assert_eq!(MADE_ON.get().unwrap().as_deref(), Some("accounts-leases"));
    until("the move's lease", || mine(Agent::Claude, 61) == vec![2]);
}

#[test]
fn another_processes_lease_is_counted_as_placed_and_as_fixed_load() {
    let d = dir().unwrap();
    let other = Other::start();
    lease::write(d, host_lease(other.pid(), 3, Class::Plain)).unwrap();
    lease::write(d, host_lease(other.pid(), 3, Class::Restricted)).unwrap();
    refresh();
    assert_eq!(foreign_counts(Pool::Claude), vec![(3, Class::Plain, 1), (3, Class::Restricted, 1)]);
    assert!(foreign_counts(Pool::Codex).is_empty());
    assert_eq!(fixed_loads(), vec![(3, RHO0, RHO0)]);
    let counts = placed(Pool::Claude, |p| {
        p.note(5, Class::Plain, marspot_accounts::unix_now());
        (p.counts(), p.count(3))
    });
    assert_eq!(counts.0, vec![(5, Class::Plain, 1), (3, Class::Plain, 1), (3, Class::Restricted, 1)]);
    assert_eq!(counts.1, 2);
}

#[test]
fn with_no_other_process_the_tally_counts_what_it_did() {
    let mut a = Placed::default();
    let now = marspot_accounts::unix_now();
    a.note(2, Class::Plain, now);
    a.note(2, Class::Restricted, now);
    a.note(2, Class::Plain, now);
    let mut b = a.clone();
    b.set_foreign(Vec::new());
    assert_eq!(a.counts(), vec![(2, Class::Plain, 2), (2, Class::Restricted, 1)]);
    assert_eq!((b.counts(), b.count(2)), (a.counts(), a.count(2)));
}

#[test]
fn a_helper_start_writes_its_lease_before_letting_go_of_the_lock() {
    let d = dir().unwrap();
    let lock = pick_lock().unwrap().unwrap();
    let at = marspot_accounts::unix_now();
    placed(Pool::Codex, |p| p.note(4, Class::Plain, at));
    flush(Pool::Codex, &lock);
    let live = lease::live(d, at).unwrap();
    let mine: Vec<&Lease> = live.iter().filter(|l| l.pid == me() && l.agent == Agent::Codex).collect();
    assert_eq!(mine.len(), 1);
    assert_eq!((mine[0].profile, mine[0].session, mine[0].holder.clone()), (4, 0, Holder::App));
    assert_eq!(mine[0].until, Some(at + super::super::placed_tally::SHOWN_WITHIN_S));
}

#[test]
fn a_moved_pane_gets_one_lease_on_its_new_account() {
    let d = dir().unwrap();
    let now = marspot_accounts::unix_now();
    let on = |p: u8| lease::live(d, now).unwrap().iter().filter(|l| l.session == 77 && l.profile == p).count();
    moved(77, 2, Class::Plain, now);
    until("the first move's lease", || on(2) == 1);
    moved(77, 6, Class::Restricted, now);
    until("the second move replaces the first", || on(6) == 1 && on(2) == 0);
}

#[test]
fn refusals_and_moves_are_appended_to_the_days_facts() {
    let d = dir().unwrap();
    let now = marspot_accounts::unix_now();
    let day = d.facts().join(format!("claude-{}.log", marspot_accounts::facts::day(now)));
    refused(41, 3, "refused fable".into(), now);
    moved(41, 5, Class::Plain, now);
    let has = |k: &str| std::fs::read_to_string(&day).unwrap_or_default().lines().any(|l| l.contains(&format!("\"kind\":\"{k}\"")) && l.contains("\"session\":41"));
    until("the refusal and the move in the facts", || has("refused") && has("moved"));
}

#[test]
fn a_dead_holders_lease_is_removed_by_the_next_pick() {
    let d = dir().unwrap();
    let mut other = Other::start();
    let l = lease::write(d, host_lease(other.pid(), 1, Class::Plain)).unwrap();
    other.kill();
    refresh();
    assert!(foreign_counts(Pool::Claude).is_empty());
    assert!(d.leases().join(&l.name).exists());
    drop(pick_lock().unwrap());
    assert!(!d.leases().join(&l.name).exists());
}
