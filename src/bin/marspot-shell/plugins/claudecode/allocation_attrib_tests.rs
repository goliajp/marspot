//! A number logged in at other accounts in turn, read through real
//! files: the profiles' configs, the feed and its address file, the
//! allocation's event files.

use std::path::{Path, PathBuf};

use marspot_term::id_hash::IdMap;
use marspot_term::test_env::{EnvGuard, TempDir};

use super::*;
use crate::plugins::claudecode::allocation_adapter::Allocation;
use crate::plugins::claudecode::allocation_inputs::{Snapshot, accounts_of};
use crate::plugins::claudecode::profiles::ProfileCache;

const NOW: i64 = 1_795_716_000;
const DAY: i64 = 86_400;

/// One account: its address, its id, its week and Fable used, and when
/// both renew.
#[derive(Clone, Copy)]
struct Acct {
    n: u8,
    week: f64,
    fable: f64,
    renews: i64,
}

impl Acct {
    fn mail(self) -> String {
        format!("user{}@example.invalid", self.n)
    }
    fn id(self) -> String {
        format!("00000000-0000-4000-8000-{:012}", self.n)
    }
}

/// The numbers and their own accounts, every week spent, renewing on
/// different days.
fn own() -> Vec<Acct> {
    let a = |n: u8, fable: f64, days: i64| Acct { n, week: 1.0, fable, renews: NOW + days * DAY + i64::from(n) * 3600 };
    vec![a(1, 0.88, 0), a(2, 1.0, 3), a(4, 1.0, 1), a(5, 0.59, 6), a(7, 1.0, 4), a(8, 0.73, 5)]
}

struct World {
    home: PathBuf,
    feed: PathBuf,
    alloc: Allocation,
    cache: ProfileCache,
    unattributed: Unattributed,
    _env: EnvGuard,
    _tmp: TempDir,
}

impl World {
    fn new(tag: &str) -> World {
        let tmp = TempDir::new(tag);
        let mut env = EnvGuard::new();
        env.set("HOME", tmp.path()).set("MARSPOT_STATE_DIR", tmp.join("state"));
        let (home, feed) = (tmp.path().to_path_buf(), tmp.join("state/usage/claude-usage.json"));
        std::fs::create_dir_all(feed.parent().unwrap()).unwrap();
        let alloc = Allocation::new(tmp.join("state/alloc_events"));
        World { home, feed, alloc, cache: ProfileCache::default(), unattributed: Unattributed::default(), _env: env, _tmp: tmp }
    }

    /// Number `n`'s config names `who`'s account, as the CLI writes it.
    fn log_in(&self, n: u8, who: Acct) {
        let dir = self.home.join(format!(".claude-profile-{n}"));
        std::fs::create_dir_all(&dir).unwrap();
        let body = format!(
            "{{\n  \"numStartups\": 1,\n  \"oauthAccount\": {{\n    \"accountUuid\": \"{}\",\n    \"emailAddress\": \"{}\",\n    \"organizationUuid\": \"00000000-0000-4000-9000-000000000001\"\n  }}\n}}\n",
            who.id(),
            who.mail()
        );
        // a new size, so the cache sees the change within one second
        let pad = " ".repeat(usize::from(who.n));
        std::fs::write(dir.join(".claude.json"), format!("{body}{pad}")).unwrap();
        std::fs::write(dir.join(".credentials.json"), r#"{"claudeAiOauth":{"accessToken":"none","expiresAt":1}}"#).unwrap();
    }

    /// A feed pass at `at`: each `(n, who)` read with number `n`'s login,
    /// the rows and the address file as the collector writes them.
    fn feed_pass(&self, at: i64, rows: &[(u8, Acct)]) {
        let iso = crate::plugins::usage::iso_utc(at);
        let row = |(n, a): &(u8, Acct)| {
            format!(
                r#"{{"name":"Claude {n}","profile":{n},"account_id":"{}","status":"{}","utilization_5h":null,"utilization_7d":{},"reset_5h":null,"reset_7d":{},"model_limits":[{{"label":"Fable","utilization":{},"reset":{},"window_minutes":10080}}],"credits":null,"tier":"default_claude_max_20x","collection":{{"status":"ok"}},"collected_at":"{iso}","as_of_7d":"{iso}"}}"#,
                a.id(),
                if a.week >= 1.0 { "rejected" } else { "allowed" },
                a.week,
                a.renews,
                a.fable,
                a.renews
            )
        };
        let body: Vec<String> = rows.iter().map(row).collect();
        std::fs::write(&self.feed, format!(r#"{{"version":1,"generated_at":"{iso}","accounts":[{}]}}"#, body.join(","))).unwrap();
        let names: Vec<String> = rows.iter().map(|(n, a)| format!(r#""Claude {n}":"{}""#, a.mail())).collect();
        std::fs::write(marspot::cc_usage::emails::path_beside(&self.feed), format!("{{{}}}", names.join(","))).unwrap();
    }

    /// One scan of the worker's at `now`; the lines it logged.
    fn scan(&mut self, now: i64) -> Vec<(&'static str, String)> {
        let profiles = self.cache.read_in(&self.home);
        let ids = self.cache.ids_in(&self.home);
        let usage = marspot::cc_usage::read_at(&self.feed).unwrap();
        let mut lines = self.alloc.logins(&profiles, now);
        lines.extend(self.unattributed.lines(unattributed(&profiles, &ids, &usage)));
        let mut accounts = accounts_of(&profiles, &ids, &usage, now);
        lines.extend(self.alloc.settled(&mut accounts, now));
        let snap = Snapshot { now, feed_at: Some(usage.generated_at), accounts, panes: Vec::new(), live: Vec::new(), refused_five: Vec::new() };
        self.alloc.record_more(&snap, &IdMap::default());
        lines
    }

    /// The shell starts again: nothing in memory, the files as they are.
    fn restart(&mut self, dir: &Path) {
        self.alloc = Allocation::new(dir.join("state/alloc_events"));
        self.cache = ProfileCache::default();
        self.unattributed = Unattributed::default();
    }

    /// Number `p`'s rows of `kind`, oldest first.
    fn rows(&self, kind: &str, p: u8) -> Vec<String> {
        self.alloc.events.read_since(NOW - DAY, NOW + DAY).into_iter().filter(|e| e.kind == kind && e.profile == Some(p)).map(|e| e.detail).collect()
    }
}

fn renews(detail: &str) -> i64 {
    detail.split_whitespace().find_map(|w| w.strip_prefix("week_renews=")).unwrap().parse().unwrap()
}

/// Number 1's config names five other accounts' addresses one after
/// another between two feed passes, the shell starts again in the
/// middle, the next pass reads number 1 with the login it has then, and
/// number 1 goes back to its own.  Each reading written under number 1
/// is one read with number 1's login, and no cycle of number 1 ends.
#[test]
fn allocation_a_number_logged_in_at_other_accounts_in_turn_takes_none_of_their_readings() {
    let mut w = World::new("alloc-attrib-turns");
    let acc = own();
    let of = |n: u8| *acc.iter().find(|a| a.n == n).unwrap();
    for a in &acc {
        w.log_in(a.n, *a);
    }
    let read_at = NOW - 100;
    w.feed_pass(read_at, &acc.iter().map(|a| (a.n, *a)).collect::<Vec<_>>());
    w.scan(NOW);
    assert_eq!(w.rows("reading", 1).len(), 1);
    for (k, n) in [7u8, 8, 4, 5].into_iter().enumerate() {
        w.log_in(1, of(n));
        let t = NOW + 40 * (k as i64 + 1);
        w.scan(t);
        w.scan(t + 2);
    }
    w.log_in(1, of(2));
    w.scan(NOW + 200);
    let dir = w._tmp.path().to_path_buf();
    w.restart(&dir);
    let lines = w.scan(NOW + 230);
    assert_eq!(w.rows("reading", 1).len(), 1, "no reading of another number's: {:?}", w.rows("reading", 1));
    assert!(lines.contains(&("alloc.reading_unattributed", "profile=1 why=another_login_since_read".into())), "{lines:?}");
    assert!(w.scan(NOW + 232).is_empty(), "said once");
    // the next pass reads number 1 with the second account's login; the
    // second number holds the same login and is read no more
    let second_reset = Acct { week: 0.0, fable: 0.0, ..of(2) };
    let rest: Vec<(u8, Acct)> = [4u8, 5, 7, 8].iter().map(|n| (*n, of(*n))).collect();
    w.feed_pass(NOW + 295, &[vec![(1, second_reset)], rest.clone()].concat());
    w.scan(NOW + 300);
    w.log_in(1, of(1));
    let lines = w.scan(NOW + 330);
    assert!(lines.contains(&("alloc.reading_unattributed", "profile=1 why=another_login_since_read".into())), "{lines:?}");
    w.feed_pass(NOW + 595, &[vec![(1, of(1)), (2, second_reset)], rest].concat());
    w.scan(NOW + 600);
    let ones: Vec<i64> = w.rows("reading", 1).iter().map(|d| renews(d)).collect();
    assert_eq!(ones, [of(1).renews, of(2).renews, of(1).renews], "{:?}", w.rows("reading", 1));
    assert!(w.rows("expiry", 1).is_empty(), "{:?}", w.rows("expiry", 1));
}

/// Number 1's config names another number's account and the feed is
/// not written again for longer than the hold on a changed login: the
/// row it has for that address was read with the other number's login
/// and is never number 1's reading.
#[test]
fn allocation_a_row_read_at_another_number_stays_out_past_the_hold() {
    let mut w = World::new("alloc-attrib-stalled");
    let acc = own();
    for a in &acc {
        w.log_in(a.n, *a);
    }
    w.feed_pass(NOW - 100, &acc.iter().map(|a| (a.n, *a)).collect::<Vec<_>>());
    w.scan(NOW);
    let eighth = acc[5];
    w.log_in(1, eighth);
    w.scan(NOW + 40);
    // past the hold on a changed login: three feed passes
    let past = NOW + 40 + 3 * crate::plugins::usage::PASS_EVERY.as_secs() as i64 + 60;
    w.scan(past);
    assert_eq!(w.rows("reading", 1).len(), 1, "{:?}", w.rows("reading", 1));
    assert!(w.rows("expiry", 1).is_empty(), "{:?}", w.rows("expiry", 1));
}
