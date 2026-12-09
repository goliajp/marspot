//! usage — marspot's own account usage feeds.
//!
//! The Claude, Codex and Kimi plugins choose which account a pane runs
//! on from the feeds this plugin collects and writes under marspot's
//! state directory, where `marspot::cc_usage` and `marspot::kimi_usage`
//! read them.  It always collects: no file another program writes is
//! looked at, read or compared with.
//!
//! Everything happens on the plugin's own thread: a pass reads the
//! keychain, runs curl and starts an app-server per codex home, any of
//! which can take seconds.

mod auth;
#[cfg(test)]
pub(in crate::plugins) mod auth_replay;
mod claude;
pub(crate) mod codex;
pub(crate) mod codex_resets;
mod credits;
mod emails;
mod feed;
mod feed_load;
mod feed_month;
mod feed_v1;
pub(in crate::plugins) mod gemini;
pub(crate) use marspot_usage_claude::http;
mod iso_time;
pub(in crate::plugins) mod jwt;
mod kimi;
mod login;
pub(in crate::plugins) mod login_read;
pub(crate) mod login_tone;
mod resets;
mod resets_store;
mod samples;
pub(in crate::plugins) mod wallets;
pub(in crate::plugins) mod for_helpers;
pub(crate) mod for_runs;
pub(crate) mod signed_in_list;

use std::path::{Path, PathBuf};
use marspot_chan::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use marspot::cc_usage;
use marspot_term::{lx_info, lx_warn};

use super::{LogLevel, Plugin, PluginError, PluginHost, PluginMetadata, PLUGIN_API_VERSION};
use feed::Account;
pub(in crate::plugins) use feed::iso_utc;

/// Long enough after launch that the first pass does not compete with
/// the panes coming up.
const FIRST_PASS_AFTER: Duration = Duration::from_secs(10);
pub(in crate::plugins) const PASS_EVERY: Duration = Duration::from_secs(300);

#[derive(Default)]
pub struct UsagePlugin {
    /// Dropping it ends the collector at its next wake.
    stop: Option<Sender<()>>,
}

impl UsagePlugin {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Plugin for UsagePlugin {
    fn metadata(&self) -> PluginMetadata {
        PluginMetadata { name: "usage", api_version: PLUGIN_API_VERSION, tick_interval_ms: 0 }
    }

    fn start(&mut self, host: &dyn PluginHost) -> Result<(), PluginError> {
        // a sandbox shares the developer's HOME: its keychain, its
        // logins and its rate limits are not a test's to spend.  What
        // it may ask is a kimi API on this machine, a test's stand-in.
        let sandbox = std::env::var_os("MARSPOT_DEV_SANDBOX").is_some();
        if sandbox && !std::env::var("KIMI_CODE_BASE_URL").is_ok_and(|base| kimi::is_local(&base)) {
            return Ok(());
        }
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
            return Ok(());
        };
        let (tx, rx) = channel();
        marspot_term::threads::Builder::new()
            .name("usage-feed".into())
            .spawn(move || run(home, rx, sandbox))
            .map_err(|e| PluginError::Other(format!("usage collector: {e}")))?;
        self.stop = Some(tx);
        host.log(LogLevel::Info, "start", "collector running");
        Ok(())
    }

    fn stop(&mut self, _host: &dyn PluginHost) {
        self.stop = None;
    }
}

fn run(home: PathBuf, stop: Receiver<()>, sandbox: bool) {
    let mut collector = Collector::new(cc_usage::own_feed_path(), cc_usage::own_codex_feed_path());
    collector.kimi_only = sandbox;
    // a stand-in codex installed in place of the vendor's has no account
    // to read, and a run that uses them must start no codex process
    collector.codex_off = super::agents::stand_in_installers().is_some();
    // a test cannot wait five minutes for the second pass
    let every = std::env::var("MARSPOT_USAGE_PASS_SECS").ok().filter(|_| sandbox).and_then(|s| s.parse().ok());
    let every = every.map_or(PASS_EVERY, Duration::from_secs);
    collector.every = every.as_secs() as i64;
    let mut wait = FIRST_PASS_AFTER;
    while let Err(RecvTimeoutError::Timeout) = stop.recv_timeout(wait) {
        collector.pass(&home, now_unix());
        wait = every;
    }
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

struct Collector {
    own_claude: PathBuf,
    own_codex: PathBuf,
    claude: Vec<Account>,
    codex: Vec<Account>,
    /// Beside the other two feeds, as `kimi-usage.json`.
    own_kimi: PathBuf,
    kimi: Vec<Account>,
    kimi_state: kimi::Kimi,
    /// A row per gemini home, with the refusals standing.
    gemini: Vec<Account>,
    /// Ask only a kimi API on this machine, and nothing else.
    kimi_only: bool,
    /// Ask no codex home: the installed codex is a stand-in.
    codex_off: bool,
    /// `usage_samples/` beside the feeds: the history of each feed
    /// marspot writes itself.
    samples: samples::Samples,
    /// Whether who collects each feed was logged yet.
    said: bool,
    /// The stored resets each pass reads.
    resets: resets::Resets,
    /// Seconds from one pass to the next.
    every: i64,
    login: login_tone::Told,
}

impl Collector {
    /// Starts from what the last run wrote, so an account that cannot
    /// be read right now still has its last numbers.
    fn new(own_claude: PathBuf, own_codex: PathBuf) -> Collector {
        let held = |path: &Path| {
            let mut accounts = feed_load::load(&std::fs::read_to_string(path).unwrap_or_default());
            emails::restore(path, &mut accounts);
            accounts
        };
        // where `marspot::kimi_usage` reads it
        let own_kimi = own_claude.with_file_name("kimi-usage.json");
        let (claude, codex, kimi) = (held(&own_claude), held(&own_codex), held(&own_kimi));
        // the refusals it holds outlive a restart
        let gemini = feed_load::load(&std::fs::read_to_string(own_claude.with_file_name("gemini-usage.json")).unwrap_or_default());
        let samples = samples::Samples::new(
            own_claude.with_file_name("usage_samples"),
            [("claude", &claude), ("codex", &codex), ("kimi", &kimi)],
        );
        Collector {
            claude,
            codex,
            kimi,
            samples,
            said: false,
            resets: resets::Resets::new(own_claude.parent().map(Path::to_path_buf).unwrap_or_default(), now_unix()),
            kimi_state: kimi::Kimi::default(),
            gemini,
            kimi_only: false,
            codex_off: false,
            every: PASS_EVERY.as_secs() as i64,
            login: login_tone::Told::load(own_claude.with_file_name("login-told.json")),
            own_claude,
            own_codex,
            own_kimi,
        }
    }

    fn pass(&mut self, home: &Path, now: i64) {
        let waits = self.own_kimi.with_file_name("kimi-waits.json");
        self.kimi = self.kimi_state.pass(home, &waits, std::mem::take(&mut self.kimi), now, self.kimi_only);
        // a machine with no kimi home gets no kimi feed
        if !self.kimi.is_empty() {
            // samples before the feed: a restart takes the feed's readings as
            // already sampled, so a death between the two must not lose rows
            sample(&mut self.samples, "kimi", &self.kimi, now);
            feed_v1::stamp_next_reads(&mut self.kimi, now, self.every);
            write("kimi", &self.own_kimi, &self.kimi, now);
        }
        if self.kimi_only {
            return;
        }
        self.say();
        let waits = claude::waits_file(&self.own_claude);
        self.claude = claude::pass(home, &waits, std::mem::take(&mut self.claude), now);
        sample(&mut self.samples, "claude", &self.claude, now);
        feed_v1::stamp_next_reads(&mut self.claude, now, self.every);
        write("claude", &self.own_claude, &self.claude, now);
        let mut own_resets = Vec::new();
        if !self.codex_off {
            self.codex = codex::pass(home, std::mem::take(&mut self.codex), now, &mut own_resets);
            let views = wallets::all("codex");
            credits::enrich(&mut self.codex, &views, now);
            sample(&mut self.samples, "codex", &self.codex, now);
            feed_v1::stamp_next_reads(&mut self.codex, now, self.every);
            write("codex", &self.own_codex, &self.codex, now);
            credits::pass(&mut self.samples, &self.codex, &views, now);
        }
        self.resets.pass(own_resets, &self.kimi, now);
        self.gemini = gemini::with_refusals(gemini::accounts(home, now), &self.gemini, &gemini::heard(), now);
        self.write_gemini(now);
        self.login.pass(&[&self.claude, &self.codex, &self.kimi, &self.gemini], now);
    }

    /// A row per gemini home, read only from the refusals the gemini
    /// plugin saw; no file without a home.
    fn write_gemini(&self, now: i64) {
        if self.gemini.is_empty() {
            return;
        }
        let path = self.own_claude.with_file_name("gemini-usage.json");
        match feed::write_atomic(&path, &feed::render_rows(self.gemini.iter(), now)) {
            Ok(()) => lx_info!("usage.feed.written", "own usage feed written", provider = "gemini", accounts = self.gemini.len()),
            Err(e) => lx_warn!("usage.feed.write_failed", &format!("{}: {e}", path.display()), provider = "gemini"),
        }
    }

    /// Who collects each provider's feed, logged once.
    fn say(&mut self) {
        if std::mem::replace(&mut self.said, true) {
            return;
        }
        lx_info!("usage.collector", "feed collector", provider = "claude", by = "marspot");
        let by = if self.codex_off { "none" } else { "marspot" };
        lx_info!("usage.collector", "feed collector", provider = "codex", by = by);
    }
}

/// The addresses first: a reader that finds a new row finds its address.
fn write(provider: &str, path: &Path, accounts: &[Account], now: i64) {
    if let Err(e) = emails::save(path, accounts) {
        lx_warn!("usage.emails.write_failed", &e.to_string(), provider = provider);
    }
    match feed::write_atomic(path, &feed::render(accounts, now)) {
        Ok(()) => lx_info!("usage.feed.written", "own usage feed written", provider = provider, accounts = accounts.len()),
        Err(e) => lx_warn!("usage.feed.write_failed", &format!("{}: {e}", path.display()), provider = provider),
    }
}

fn sample(samples: &mut samples::Samples, agent: &'static str, accounts: &[Account], now: i64) {
    match samples.record(agent, accounts, now) {
        Ok(0) => {}
        Ok(rows) => lx_info!("usage.samples.written", "own readings sampled", provider = agent, rows = rows),
        Err(e) => lx_warn!("usage.samples.write_failed", &e.to_string(), provider = agent),
    }
}

#[cfg(test)]
#[path = "samples_tests.rs"]
mod samples_tests;

#[cfg(test)]
#[path = "no_devops_tests.rs"]
mod no_devops_tests;

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_794_290_114;

    /// A pass over a home with no accounts makes no request and starts
    /// no process, which is what lets a test run one.  A fresh feed
    /// another program keeps under `HOME` changes nothing: marspot
    /// writes its own feeds every pass.
    #[test]
    fn a_pass_writes_its_own_feeds_whatever_else_is_fresh() {
        let dir = marspot_term::test_env::TempDir::new("usage-pass");
        let home = dir.join("home");
        let elsewhere = home.join(".local/state/devops");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let fresh = format!(r#"{{"generated_at":"{}","accounts":[]}}"#, feed::iso_utc(NOW - 60));
        std::fs::write(elsewhere.join("claude-usage.json"), &fresh).unwrap();
        std::fs::write(elsewhere.join("codex-usage.json"), &fresh).unwrap();
        let (own_claude, own_codex) = (dir.join("usage/claude-usage.json"), dir.join("usage/codex-usage.json"));

        let mut c = Collector::new(own_claude.clone(), own_codex.clone());
        c.pass(&home, NOW);
        for own in [&own_claude, &own_codex] {
            let written = std::fs::read_to_string(own).expect("marspot wrote its own feed");
            assert!(written.contains(&format!(r#""generated_at":"{}""#, feed::iso_utc(NOW))), "{written}");
        }
        assert!(!c.own_kimi.exists(), "and there is no kimi home to write about");
        assert_eq!(c.own_kimi, dir.join("usage/kimi-usage.json"));
    }

    /// A refusal the gemini plugin saw is in the gemini feed after the
    /// next pass, and in the one after a restart, when nothing has been
    /// heard again.
    #[test]
    fn a_gemini_refusal_is_written_and_outlives_a_restart() {
        let dir = marspot_term::test_env::TempDir::new("usage-gemini-refusal");
        let home = dir.join("home");
        std::fs::create_dir_all(home.join(".gemini-profile-1")).unwrap();
        std::fs::create_dir_all(home.join(".gemini-profile-2")).unwrap();
        let (own_claude, own_codex) = (dir.join("usage/claude-usage.json"), dir.join("usage/codex-usage.json"));
        let own_gemini = dir.join("usage/gemini-usage.json");
        gemini::heard_refusal(1, crate::plugins::gemini::Scope::Model("gemini-2.5-pro".into()), NOW - 60, None);
        let statuses = || {
            let read = marspot::cc_usage::parse(&std::fs::read_to_string(&own_gemini).unwrap()).expect("one account read");
            read.accounts.iter().map(|a| (a.name.clone(), a.status.clone(), a.model_limits.iter().map(|m| (m.label.clone(), m.reset)).collect::<Vec<_>>())).collect::<Vec<_>>()
        };
        let want = vec![("Gemini 1".to_string(), "rejected".to_string(), vec![("gemini-2.5-pro".to_string(), None)])];
        for (n, now) in [NOW, NOW + 300].into_iter().enumerate() {
            if n == 1 {
                gemini::forget();
            }
            let mut c = Collector::new(own_claude.clone(), own_codex.clone());
            c.codex_off = true;
            c.pass(&home, now);
            assert_eq!(statuses(), want, "pass {n}: the unread account is left out by the reader");
        }
        let body = std::fs::read_to_string(&own_gemini).unwrap();
        assert!(body.contains(&format!(r#""collected_at":"{}""#, feed::iso_utc(NOW - 60))), "the refusal's time: {body}");
    }

    /// With the stand-in installers the codex feed is neither asked for
    /// nor written; Claude's still is.
    #[test]
    fn a_pass_with_stand_in_clis_leaves_codex_alone() {
        let dir = marspot_term::test_env::TempDir::new("usage-pass-stand-in");
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let (own_claude, own_codex) = (dir.join("usage/claude-usage.json"), dir.join("usage/codex-usage.json"));
        let mut c = Collector::new(own_claude.clone(), own_codex.clone());
        c.codex_off = true;
        c.pass(&home, NOW);
        assert!(own_claude.exists() && !own_codex.exists());
    }

    #[test]
    fn a_restart_starts_from_the_feed_the_last_run_wrote() {
        let dir = marspot_term::test_env::TempDir::new("usage-restart");
        let own = dir.join("usage/claude-usage.json");
        let held = Account {
            name: "Claude 1".into(),
            email: "a@b".into(),
            seven_day: Some(feed::Window::new(0.42, Some(NOW + 3_600), NOW)),
            last_read: NOW,
            ..Account::default()
        };
        write("claude", &own, std::slice::from_ref(&held), NOW);
        let body = std::fs::read_to_string(&own).unwrap();
        assert!(!body.contains("a@b"), "the feed names no address: {body}");
        let c = Collector::new(own, dir.join("usage/codex-usage.json"));
        assert_eq!(c.claude, vec![held], "the address comes back from the file beside it");
        assert!(c.codex.is_empty());
    }

    /// A feed an earlier version wrote, with an address in each row and
    /// no version, is read once and rewritten in the current form.
    #[test]
    fn an_older_feed_is_taken_over_and_rewritten_without_addresses() {
        let dir = marspot_term::test_env::TempDir::new("usage-migrate");
        let own = dir.join("usage/claude-usage.json");
        let old = r#"{"generated_at":"2026-11-10T05:55:14+00:00","accounts":[{"name":"Claude 1","email":"a@b",
            "status":"auth_error","utilization_5h":null,"utilization_7d":0.42,"reset_5h":null,"reset_7d":1794293714,
            "model_limits":[],"credits":{"enabled":false,"resets_available":null,"resets_expire_at":null},
            "tier":"","collected_at":"2026-11-10T05:55:14+00:00"}]}"#;
        feed::write_atomic(&own, old).unwrap();
        let c = Collector::new(own.clone(), dir.join("usage/codex-usage.json"));
        let a = &c.claude[0];
        assert_eq!((a.email.as_str(), a.last_read, a.read.clone()), ("a@b", NOW, feed::ReadState::AuthFailed));
        assert_eq!(a.seven_day.as_ref().map(|w| w.util), Some(0.42));

        write("claude", &own, &c.claude, NOW + 300);
        let body = std::fs::read_to_string(&own).unwrap();
        assert!(body.starts_with(r#"{"version":1,"#) && !body.contains("a@b"), "{body}");
        let read = marspot::cc_usage::read_at(&own).expect("marspot's reader");
        assert_eq!((read.accounts[0].email.as_str(), read.accounts[0].util_7d), ("a@b", Some(0.42)));
    }
}
