//! What the sweep keeps across restarts (the heads-up ledger and the
//! refusals seen) and what it forgets of panes gone.

use super::super::*;

const HEADS_UP_FILE: &str = "heads_up.tsv";

impl ClaudecodePlugin {
    /// What is kept per pane, forgotten for the panes the scan did not see.
    pub(in crate::plugins::claudecode) fn forget_unseen(&mut self, host: &dyn PluginHost, result: &ScanResult) {
        let seen = |sid: &u64| result.sessions_seen.contains(sid);
        self.moved_at.retain(|sid, _| seen(sid));
        self.rebalanced.retain(|sid, _| seen(sid));
        self.rebalance_said.retain(|sid, _| seen(sid));
        self.alloc_moved.retain(|sid| seen(&sid));
        self.relaunch.retain(|sid| seen(&sid));
        self.rules.retain(|sid| seen(&sid));
        self.settle_logins(host, result);
        self.persist_logins(host);
        self.retain_boundaries(host, result);
        self.heads_up.retain(|sid, _| seen(sid));
        self.unjudged.retain(|sid| seen(sid));
        self.forget_logins(host, result);
    }

    /// What panes met at a number logged in to another account since, or
    /// gone, is not that account's: it is forgotten.
    fn forget_logins(&mut self, host: &dyn PluginHost, result: &ScanResult) {
        if result.profiles.is_empty() {
            return;
        }
        for p in self.refused.logins(&result.profiles, rooms::unix_now()) {
            host.log(LogLevel::Info, "quota.login_changed", &format!("profile={p} refusals=forgotten"));
        }
    }

    pub(in crate::plugins::claudecode) fn load_heads_up(&mut self, host: &dyn PluginHost) {
        let Ok(dir) = host.state_dir() else { return };
        if let Ok(text) = fs::read_to_string(dir.join(HEADS_UP_FILE)) {
            self.heads_up = heads_up::Ledger::decode(&text);
        }
    }

    pub(in crate::plugins::claudecode) fn load_refused(&mut self, host: &dyn PluginHost) {
        let Ok(dir) = host.state_dir() else { return };
        if let Ok(text) = fs::read_to_string(dir.join(seen::FILE)) {
            self.refused = seen::Seen::decode(&text);
        }
    }

    pub(super) fn persist_refused(&mut self, host: &dyn PluginHost) {
        let Some(text) = self.refused.changed() else { return };
        let Ok(dir) = host.state_dir() else { return };
        // the scan worker reads this file on its own thread: never let it see half of one
        if let Err(e) = crate::plugins::handoff::write_atomic(&dir.join(seen::FILE), text.as_bytes()) {
            host.log(LogLevel::Warn, "quota.refused_persist_failed", &format!("{e}"));
        }
    }

    pub(super) fn persist_heads_up(&mut self, host: &dyn PluginHost) {
        let Some(text) = self.heads_up.changed() else { return };
        let Ok(dir) = host.state_dir() else { return };
        if let Err(e) = fs::write(dir.join(HEADS_UP_FILE), text) {
            host.log(LogLevel::Warn, "quota.heads_up_persist_failed", &format!("{e}"));
        }
    }
}
