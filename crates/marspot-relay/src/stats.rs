//! The relay's counters, and its memory as the process sees it, for a
//! line every few seconds when asked (`--stats`): what an operator
//! watches and what the soak reads.

use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default)]
pub struct Stats {
    /// Studios registered now.
    pub studios: AtomicU64,
    /// Device sessions joined now.
    pub sessions: AtomicU64,
    /// Device sessions joined since start.
    pub joined: AtomicU64,
    /// Bytes forwarded, both directions.
    pub bytes: AtomicU64,
    /// Device calls for a route with no studio.
    pub offline: AtomicU64,
    /// Device calls refused at a cap, or whose studio did not join.
    pub refused: AtomicU64,
    /// Studio registrations that failed their proof.
    pub bad_registrations: AtomicU64,
    /// Times a forward waited on its route's rate.
    pub rate_waits: AtomicU64,
    /// Calls from a web page that is not allowed.
    pub origin_refused: AtomicU64,
    /// Calls past their source's rate.
    pub rate_refused: AtomicU64,
    /// Routes or waiting devices past their source's share.
    pub share_refused: AtomicU64,
    /// Calls whose front end named no client address, or new sources
    /// past a source table full of holders.
    pub source_refused: AtomicU64,
    /// Connections refused at the gate: past their source's connections
    /// or handshake rate, the front end's or the global cap, or a
    /// source table full of holders.
    pub connection_refused: AtomicU64,
}

pub fn add(c: &AtomicU64, n: u64) {
    c.fetch_add(n, Ordering::Relaxed);
}

pub fn sub(c: &AtomicU64) {
    c.fetch_sub(1, Ordering::Relaxed);
}

impl Stats {
    pub fn line(&self, uptime_s: u64) -> String {
        let g = |c: &AtomicU64| c.load(Ordering::Relaxed);
        let (rss, heap) = memory();
        format!(
            "stats t={uptime_s}s rss_kib={rss} heap_bytes={heap} studios={} sessions={} joined={} bytes={} offline={} refused={} bad_registrations={} rate_waits={} origin_refused={} rate_refused={} share_refused={} source_refused={} connection_refused={}",
            g(&self.studios),
            g(&self.sessions),
            g(&self.joined),
            g(&self.bytes),
            g(&self.offline),
            g(&self.refused),
            g(&self.bad_registrations),
            g(&self.rate_waits),
            g(&self.origin_refused),
            g(&self.rate_refused),
            g(&self.share_refused),
            g(&self.source_refused),
            g(&self.connection_refused)
        )
    }
}

/// Resident set (KiB) and bytes the allocator has handed out and not
/// had back; 0 where the platform does not say.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn memory() -> (u64, u64) {
    let rss = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("VmRSS:")).and_then(|l| l.split_whitespace().nth(1)?.parse().ok()))
        .unwrap_or(0);
    // SAFETY: mallinfo2 takes nothing and returns a plain struct
    let m = unsafe { libc::mallinfo2() };
    (rss, (m.uordblks + m.hblkhd) as u64)
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn memory() -> (u64, u64) {
    (0, 0)
}
