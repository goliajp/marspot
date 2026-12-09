//! Each codex account's paid balance as its panes' rollouts read it,
//! and the facts that come of it, for the record only.
//!
//! Every reading carries the account's week and its credits balance.
//! The readings of one pass, from every pane, are taken in time order
//! per account, and each drop of the balance from the reading before is
//! one fact: `spend` when the week was already used up (codex takes
//! credits only then), with the pane, the amount and the tokens of the
//! reply the reading came with; `wallet_drop` otherwise, a drop nothing
//! explains (credits ending, or another product spending them).  A
//! balance that does not read is no reading: no fact, the last one held.
//!
//! Panes on one account reply concurrently, and a reply can carry the
//! balance from before another pane's charge, so the readings in time
//! order rise and fall.  A stale reading still comes after the same
//! pane's previous one, so it is no higher than that one.  A rise is
//! such a stale reading, no fact and the lower balance held, when it is
//! no higher than the pane's previous reading and no larger than what
//! the account spent in the last `STALE_S`; a pane with no reading yet
//! (a new pane, or every pane after a restart) has only the second
//! test.  Taking a stale reading would count the same charge again at
//! the next reading.  Any other rise is credits added and is taken.
//! The cost: credits added that are fewer than the last `STALE_S` of
//! spending, and read first by panes that read no lower before them,
//! are not seen until a pane whose previous reading was lower reads, or
//! at most `STALE_S` after the last spend counted; what was spent from
//! them meanwhile makes no fact.  Drops nothing explains are left out
//! of the window: no stale rise of 2026-12-05 to 12-09 needed one, and
//! a purchase soon after credits ended would otherwise look stale.
//!
//! The spend facts telescope: however many readings a pass skips, their
//! sum over a span is the balance's drop over it.  A restart takes the
//! last balance from the newest `spend` or `wallet_drop` fact, so the
//! tail read again yields no fact twice.  When a day from that fact's
//! on dropped some of these facts past its budget, the balance read
//! back is older than the facts that were dropped, and the first
//! reading after the restart would count all of them as one spend: the
//! account then starts with no balance, and that reading makes no fact.
//! Nothing here decides anything.
//!
//! The balance an account is first seen with is written once to
//! `credit_lots.tsv`, and the account's lot is dated from it or from an
//! earlier sighting in the shared rollouts (`credit_lots`).

use marspot_term::id_hash::{IdMap, IdSet};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use super::alloc::{CodexAlloc, Log, Snapshot};
use super::alloc_per_point::{Period, PeriodStore};
use super::alloc_rollout::CxTokens;
use super::credit_lots::LotLog;
use marspot_agent::types::wallet::{Cap, View};
use crate::plugins::usage::wallets;
use crate::plugins::claudecode::allocation_budget::{self, FACTS};
use crate::plugins::claudecode::allocation_events::{DAY, Event};

/// A balance this much lower is a drop; the balance has ten decimals.
const DROP_EPS: f64 = 1e-6;

/// Drops nothing explains kept per account, and for how long.
const DROPS_KEPT: usize = 64;
const DROPS_FOR_S: i64 = 7 * DAY;

/// Spends of the last day kept per account; a reply every few seconds
/// for a day is far fewer.
const SPENDS_KEPT: usize = 32_768;

/// How far back the spends a stale reading may predate reach.  In the
/// shared rollouts of 2026-12-05 to 12-09 (two accounts, 19125 stale
/// readings) a stale reading was at most 156 credits above the lowest
/// balance and the spends of the last 297 s covered every one; none was
/// above its pane's previous reading.
const STALE_S: i64 = 3600;

/// A week used at least this much is used up.
const FULL: f64 = 1.0 - 1e-9;

/// One reading as a pane's rollout gave it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Seen {
    pub at: i64,
    pub sid: u64,
    pub profile: u8,
    /// The pane's class as the events spell it.
    pub class: &'static str,
    pub week: Option<(f64, i64)>,
    pub balance: Option<f64>,
    pub cap: Option<Cap>,
    /// `None` when the reading came without the reply's usage.
    pub tokens: Option<CxTokens>,
}

#[derive(Debug, Default)]
struct Acct {
    /// The newest reading a fact was decided from.
    at: i64,
    balance: Option<f64>,
    week_full: bool,
    cap: Option<Cap>,
    spends: VecDeque<(i64, f64)>,
    drops: VecDeque<(i64, f64)>,
    spending_told: bool,
    /// Per live pane, the balance its newest reading gave.
    read: IdMap<u64, f64>,
}

pub(super) struct Wallets {
    /// The codex events directory.
    events: PathBuf,
    pending: Vec<Seen>,
    /// Per pane, the model its last turn started on.
    models: IdMap<u64, String>,
    accounts: IdMap<u8, Acct>,
    pub(super) periods: PeriodStore,
    pub(super) lots: LotLog,
}

impl Wallets {
    /// `events` is the codex events directory; the period files sit
    /// beside it.
    pub(super) fn new(events: &Path) -> Wallets {
        let dir = events.parent().unwrap_or(events);
        let lots = LotLog::new(dir.join("credit_lots.tsv"), homes(dir));
        Wallets { events: events.to_path_buf(), pending: Vec::new(), models: IdMap::default(), accounts: IdMap::default(), periods: PeriodStore::new(dir), lots }
    }

    pub(super) fn seen(&mut self, s: Seen) {
        self.pending.push(s);
    }

    pub(super) fn model(&mut self, sid: u64, model: String) {
        self.models.insert(sid, model);
    }

    /// A kept `spend` or `wallet_drop` fact, read back on a restart.
    pub(super) fn restore(&mut self, e: &Event, now: i64) {
        let word = |k: &str| e.detail.split(' ').find_map(|w| w.strip_prefix(k)?.strip_prefix('='))?.parse::<f64>().ok();
        let (Some(profile), Some(amount), Some(balance)) = (e.profile, word("amount"), word("balance")) else { return };
        let a = self.accounts.entry(profile).or_default();
        if e.at >= a.at {
            a.at = e.at;
            a.balance = Some(balance);
            a.week_full = e.kind == "spend";
        }
        if e.kind == "spend" {
            if e.at > now - DAY {
                push_capped(&mut a.spends, (e.at, amount), SPENDS_KEPT);
            }
        } else if e.at > now - DROPS_FOR_S {
            push_capped(&mut a.drops, (e.at, amount), DROPS_KEPT);
        }
    }

    /// After the facts from `from` on are read back: an account whose
    /// newest fact is no later than the end of a day that dropped some
    /// facts has no balance to go on from.
    pub(super) fn restored(&mut self, from: i64, now: i64) {
        let short = allocation_budget::short_days(&self.events, &FACTS, from, now);
        for a in self.accounts.values_mut() {
            if short.iter().any(|day| a.at < day + DAY) {
                a.balance = None;
            }
        }
    }

    /// Each account with a balance, its spends summed as of `now`.
    fn views(&self, now: i64) -> Vec<(u8, View)> {
        let since = |q: &VecDeque<(i64, f64)>, from: i64| q.iter().rev().take_while(|(at, _)| *at > from).map(|(_, x)| x).sum::<f64>();
        let mut out: Vec<(u8, View)> = self
            .accounts
            .iter()
            .filter_map(|(p, a)| {
                let view = View {
                    at: a.at,
                    balance: a.balance?,
                    week_full: a.week_full,
                    cap: a.cap.clone(),
                    spent_24h: since(&a.spends, now - DAY),
                    spent_1h: since(&a.spends, now - 3600),
                    last_spend: a.spends.back().map(|(at, _)| *at),
                    drops: a.drops.iter().copied().collect(),
                    lot: self.lots.lot(*p),
                };
                Some((*p, view))
            })
            .collect();
        marspot_sort::by_key(&mut out, |(p, _)| *p);
        out
    }
}

/// Where the codex accounts' homes are; a test's are beside its state.
#[cfg(not(test))]
fn homes(_state: &Path) -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

#[cfg(test)]
fn homes(state: &Path) -> PathBuf {
    state.join("home")
}

impl Acct {
    /// Whether pane `sid` reading `balance` at `at` is a stale reading
    /// rather than credits added.
    fn stale(&self, sid: u64, at: i64, balance: f64) -> bool {
        let Some(was) = self.balance.filter(|was| balance > *was) else { return false };
        let spent: f64 = self.spends.iter().rev().take_while(|(t, _)| *t > at - STALE_S).map(|(_, x)| x).sum();
        balance - was <= spent && self.read.get(&sid).is_none_or(|own| balance <= *own)
    }
}

fn push_capped(q: &mut VecDeque<(i64, f64)>, item: (i64, f64), cap: usize) {
    if q.len() >= cap {
        q.pop_front();
    }
    q.push_back(item);
}

impl CodexAlloc {
    /// This pass's readings, in time order, into facts and periods; then
    /// what the accounts' balances read is published.
    pub(super) fn settle_wallets(&mut self, snap: &Snapshot, log: &mut Log) {
        let mut pending = std::mem::take(&mut self.wallets.pending);
        marspot_sort::by_key(&mut pending, |s| s.at);
        for s in pending {
            // a reading already decided from, read again, counts nowhere
            let Some(spent) = self.wallet_fact(&s, snap.now, log) else { continue };
            let model = self.wallets.models.get(&s.sid).cloned();
            if let Some(done) = self.wallets.periods.take(&s, model.as_deref(), spent) {
                self.period_done(s.profile, done, snap.now, log);
            }
        }
        let now = snap.now;
        let seen: Vec<u8> = self.wallets.accounts.iter().filter(|(_, a)| a.balance.is_some()).map(|(p, _)| *p).collect();
        self.wallets.lots.scan(seen, now, log);
        let live: IdSet<u64> = snap.panes.iter().map(|p| p.sid).collect();
        for a in self.wallets.accounts.values_mut() {
            a.read.retain(|sid, _| live.contains(sid));
            while a.spends.front().is_some_and(|(at, _)| *at <= now - DAY) {
                a.spends.pop_front();
            }
            while a.drops.front().is_some_and(|(at, _)| *at <= now - DROPS_FOR_S) {
                a.drops.pop_front();
            }
        }
        self.wallets.models.retain(|sid, _| live.contains(sid));
        if let Err(e) = self.wallets.periods.save(now) {
            log.push(("codex.wallet.periods_failed", e.to_string()));
        }
        wallets::publish("codex", self.wallets.views(now));
    }

    /// The fact one reading makes, if any; the amount spent when it is a
    /// spend, `None` for a reading no newer than the last decided from.
    fn wallet_fact(&mut self, s: &Seen, now: i64, log: &mut Log) -> Option<f64> {
        let a = self.wallets.accounts.entry(s.profile).or_default();
        if s.at <= a.at {
            return None;
        }
        a.at = s.at;
        a.cap = s.cap.clone();
        let full = s.week.is_some_and(|(used, _)| used >= FULL);
        a.week_full = full;
        if !full {
            a.spending_told = false;
        }
        let Some(balance) = s.balance else { return Some(0.0) };
        let stale = a.stale(s.sid, s.at, balance);
        a.read.insert(s.sid, balance);
        if stale {
            return Some(0.0);
        }
        let drop = a.balance.map_or(0.0, |was| was - balance);
        a.balance = Some(balance);
        self.wallets.lots.sighted(s.profile, s.at, balance, now, log);
        if drop <= DROP_EPS {
            return Some(0.0);
        }
        let (kind, detail) = if full {
            push_capped(&mut a.spends, (s.at, drop), SPENDS_KEPT);
            let model = self.wallets.models.get(&s.sid).map_or("-", String::as_str);
            ("spend", format!("amount={drop:.6} balance={balance:.6} {} model={model}", s.tokens.as_ref().map_or_else(|| "in=- cached=- out=-".to_string(), CxTokens::words)))
        } else {
            push_capped(&mut a.drops, (s.at, drop), DROPS_KEPT);
            let week = s.week.map_or_else(|| "-".to_string(), |(u, _)| format!("{u:.2}"));
            log.push(("codex.wallet.drop", format!("P{} amount={drop:.6} balance={balance:.6} week={week} sid={}", s.profile, s.sid)));
            ("wallet_drop", format!("amount={drop:.6} balance={balance:.6} week={week}"))
        };
        if full && !std::mem::replace(&mut a.spending_told, true) {
            log.push(("codex.wallet.spending", format!("P{} spends credits: week used up, balance {balance:.2} sid={}", s.profile, s.sid)));
        }
        let ev = Event { at: s.at, sid: s.sid, kind: kind.to_string(), profile: Some(s.profile), class: s.class.to_string(), detail };
        if let Err(e) = self.events.append(&ev) {
            log.push(("codex.alloc.events_failed", format!("{e}")));
        }
        Some(if full { drop } else { 0.0 })
    }

    fn period_done(&mut self, profile: u8, done: Period, now: i64, log: &mut Log) {
        match self.wallets.periods.record(profile, &done, now) {
            Ok(Some(line)) => log.push(("codex.wallet.per_point", line)),
            Ok(None) => {}
            Err(e) => log.push(("codex.wallet.per_point_failed", e.to_string())),
        }
    }
}
