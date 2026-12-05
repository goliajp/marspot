//! What the app's scan hands the shared directory: the other processes'
//! leases are read back, and the Claude readings the scan has are
//! written for the processes that do not poll themselves.

use std::sync::atomic::{AtomicI64, Ordering};

use marspot_accounts::usage::{self, AccountUsage, Readings, WindowReading};
use marspot_accounts::{Agent, FileLock};

use crate::plugins::claudecode::allocation_inputs::{AccountIn, accounts_of};
use crate::plugins::handoff;

/// The window of the Fable model, as the feed labels its cap.
const FABLE_WINDOW: &str = "model:fable";

/// The feed last written to the directory, by when it was generated.
static WRITTEN: AtomicI64 = AtomicI64::new(i64::MIN);

/// A scan read `usage`.  Off the main loop.
pub(in crate::plugins) fn on_scan(usage: Option<&marspot::cc_usage::CcUsage>) {
    super::refresh();
    let (Some(d), Some(usage)) = (super::dir(), usage) else { return };
    if WRITTEN.load(Ordering::Relaxed) == usage.generated_at {
        return;
    }
    // another process polls and writes the readings: leave them to it
    let Ok(Some(_poll)) = FileLock::poll(d) else { return };
    let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) else { return };
    let profiles: Vec<(u8, Option<String>)> =
        handoff::profiles(handoff::Agent::Claude).iter().map(|(n, _)| (*n, crate::plugins::claudecode::profiles::profile_email(&home, *n))).collect();
    let now = marspot_accounts::unix_now();
    match usage::write(d, &readings_of(&accounts_of(&profiles, &crate::plugins::claudecode::profiles::login_ids(), usage, now), usage.generated_at)) {
        Ok(()) => WRITTEN.store(usage.generated_at, Ordering::Relaxed),
        Err(e) => marspot::lx_warn!("accounts.readings_write_failed", &e.to_string()),
    }
}

/// The readings file's form of the planner's accounts.
pub(super) fn readings_of(accounts: &[AccountIn], read_at: i64) -> Readings {
    let accounts = accounts
        .iter()
        .map(|a| {
            let mut windows = vec![WindowReading { name: "week".into(), used: a.week_used.clamp(0.0, 10.0), resets_at: Some(a.week_renews) }];
            if let Some(u) = a.fable_used.filter(|_| a.fable_known) {
                windows.push(WindowReading { name: FABLE_WINDOW.into(), used: u.clamp(0.0, 10.0), resets_at: Some(a.fable_renews) });
            }
            AccountUsage { profile: a.profile, label: format!("P{}", a.profile), open: a.open, read_at: a.measured_at, windows, refused_at: None, missed_at: None }
        })
        .collect();
    Readings { agent: Agent::Claude, read_at, accounts }
}
