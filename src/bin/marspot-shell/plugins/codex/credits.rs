//! What each codex account's paid credits are doing: the balance its
//! panes' rollouts and the usage feed report, and whether it fell while
//! the account's week was used up.
//!
//! Codex spends credits by itself once a week is used up, without a
//! refusal and without saying so; a balance that falls in that state is
//! the only sign of it.

use marspot_term::id_hash::IdMap;

use marspot_peer::json;

use super::alloc::{AccountIn, CodexAlloc, Snapshot, WEEK_S};
use super::alloc_rollout::balance_of;
use super::stop_paying::FRESH_S;

/// A week counts as used up from this fraction (the answers give whole
/// percents, so 100% reads as 1.0).
pub(super) const SPENT: f64 = 0.999;

/// A drop smaller than this is a reading's rounding, not spending.
const FALL_EPS: f64 = 0.001;

/// Renewals this close are the same week (two reads can differ by a second).
const SAME_WEEK_S: i64 = 86_400;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Wallet {
    last: Option<(i64, f64)>,
    /// The renewal of the used-up week the last reading was taken in.
    last_spent: Option<i64>,
    /// The renewal of the week in which the balance last fell while
    /// that week was used up.
    fell_in: Option<i64>,
}

/// Per account, its newest balance and whether it fell; keyed by
/// profile number, so bounded by it.
#[derive(Debug, Default)]
pub(super) struct Wallets(IdMap<u8, Wallet>);

impl Wallets {
    /// A balance read at `at`; `spent` is the renewal of the account's
    /// week when that week was used up at the reading.  A reading no
    /// newer than the last is an old one.  A fall counts only between two
    /// readings of the same used-up week: across a renewal or from a
    /// reading before the week was used up it says nothing about credits.
    pub(super) fn saw(&mut self, profile: u8, at: i64, balance: f64, spent: Option<i64>) {
        let w = self.0.entry(profile).or_default();
        if w.last.is_some_and(|(was, _)| at <= was) {
            return;
        }
        if let (Some((_, before)), Some(was), Some(renews)) = (w.last, w.last_spent, spent)
            && (was - renews).abs() < SAME_WEEK_S
            && balance < before - FALL_EPS
        {
            w.fell_in = Some(renews);
        }
        w.last = Some((at, balance));
        w.last_spent = spent;
    }

    /// Account `profile` is another account now, or gone.
    pub(super) fn forget(&mut self, profile: u8) {
        self.0.remove(&profile);
    }

    pub(super) fn balance(&self, profile: u8) -> Option<(i64, f64)> {
        self.0.get(&profile)?.last
    }

    /// Its balance fell during the week that renews at `renews`.
    pub(super) fn fell(&self, profile: u8, renews: i64) -> bool {
        self.0.get(&profile).and_then(|w| w.fell_in).is_some_and(|r| (r - renews).abs() < SAME_WEEK_S)
    }
}

impl CodexAlloc {
    /// A rollout's balance reading, taken after the week reading it came with.
    pub(super) fn credit_reading(&mut self, profile: u8, at: i64, balance: Option<f64>) {
        let Some(balance) = balance else { return };
        let spent = self.limits.get(&profile).filter(|(_, used, renews)| *used >= SPENT && *renews > at).map(|l| l.2);
        self.credit_seen.saw(profile, at, balance, spent);
    }
}

/// One codex account as the credits rule sees it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Acct {
    pub profile: u8,
    /// The newer of the feed's and a rollout's week reading.
    pub week_used: f64,
    pub renews: i64,
    /// When that reading was taken.
    pub at: i64,
    pub open: bool,
    pub balance: Option<(i64, f64)>,
    /// Its balance fell during this week while the week was used up.
    pub falling: bool,
}

impl Acct {
    /// Its week is used up and not renewed.  Only that spends credits: a
    /// refusal for another reason (the 5-hour window, a login error, a
    /// stale reading) leaves the week's allowance where it is.
    pub(super) fn exhausted(&self, now: i64) -> bool {
        self.renews > now && self.week_used >= SPENT
    }

    /// It runs its panes on paid credits.
    pub(super) fn paying(&self, now: i64) -> bool {
        self.exhausted(now) && self.falling
    }

    /// Why a pane on it should leave: `paying` when its balance is
    /// falling, `exhausted` when its week is used up and it still has
    /// credits, which codex spends without asking from the first turn on.
    pub(super) fn leave_reason(&self, now: i64) -> Option<&'static str> {
        if !self.exhausted(now) {
            return None;
        }
        if self.falling {
            return Some("paying");
        }
        self.balance.is_some_and(|(_, b)| b > 0.0).then_some("exhausted")
    }

    /// A pane put on it now would spend paid credits, at once or before
    /// it has stayed: there is less than `need` of its week left, or the
    /// reading is too old to say, and it is not known to have no credits.
    pub(super) fn would_pay(&self, now: i64, need: f64) -> bool {
        let none = !self.falling && self.balance.is_some_and(|(_, b)| b <= 0.0);
        !none && (self.exhausted(now) || 1.0 - self.week_used < need || now - self.at > FRESH_S)
    }
}

/// What an allocation pass read for the credits rule: every account,
/// and each pane's rate of use by session id.
pub(super) struct Credit {
    pub now: i64,
    pub accts: Vec<Acct>,
    pub rates: IdMap<u64, f64>,
}

/// The renewal of `a`'s week when the feed reads it as used up at `now`.
pub(super) fn spent_week(a: &AccountIn, now: i64) -> Option<i64> {
    (a.week_renews > now && a.week_used >= SPENT).then_some(a.week_renews)
}

/// Every account of the snapshot, judged by the newer of the feed's and
/// a rollout's week reading.
pub(super) fn accounts(snap: &Snapshot, limits: &IdMap<u8, (i64, f64, i64)>, wallets: &Wallets) -> Vec<Acct> {
    snap.accounts
        .iter()
        .map(|a| {
            let (mut week_used, mut renews, at) = match limits.get(&a.profile) {
                Some((at, used, renews)) if *at > a.measured_at => (*used, *renews, *at),
                _ => (a.week_used, a.week_renews, a.measured_at),
            };
            if renews <= snap.now {
                (week_used, renews) = (0.0, renews + WEEK_S);
            }
            let falling = wallets.fell(a.profile, renews);
            Acct { profile: a.profile, week_used, renews, at, open: a.open, balance: wallets.balance(a.profile), falling }
        })
        .collect()
}

/// When the codex usage feed was written and each account's credits
/// balance in it, by profile number (`Codex N` is profile N).  The feed
/// is another program's file.
pub(super) fn feed_balances(body: &str) -> Option<(i64, Vec<(u8, f64)>)> {
    let v = json::parse(body).ok()?;
    let at = v.str_at("generated_at").and_then(|t| marspot::cc_usage::parse_iso_utc(t.to_string()))?;
    let list = v
        .get("accounts")?
        .arr()
        .iter()
        .filter_map(|a| {
            let name = a.str_at("name")?;
            let n = if name == "Codex" { 0 } else { name.strip_prefix("Codex ")?.parse().ok()? };
            Some((n, balance_of(a)?))
        })
        .collect();
    Some((at, list))
}

/// What leaves a helper's account open to paying it with credits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::plugins) enum Pays {
    /// The feed has no week reading for the account, or none with its time.
    Unread,
    /// The same, for an account the usage collector never reads: its home
    /// has no CLI of codex's own installer.
    Unreadable,
    /// Its week reading is too old to say.
    Stale,
    /// Its week has too little left for the helper, or none.
    Week,
}

/// Whether an account's paid credits would take work, by the wallet its
/// feed row carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::plugins) enum Spendable {
    /// Spendable: read fresh, switched on, spending by itself, with a
    /// balance or no limit.
    Yes,
    /// Not spendable: read fresh, switched off, asking or refusing,
    /// empty, or at its cap.
    No,
    /// No wallet, one read too long ago, or one that leaves out what
    /// would say either.
    Unknown,
}

/// What the `credits` object of a codex feed row, read at `now`, says of
/// spending.  Only the wallet's own reading time counts, never the
/// feed's.
pub(in crate::plugins) fn spendable(credits: Option<&json::Value>, now: i64) -> Spendable {
    use marspot_agent::types::account::Spend;
    use marspot_agent::types::wallet::Cap;
    use json::Value;
    let Some(c) = credits.filter(|c| **c != Value::Null) else { return Spendable::Unknown };
    if c.get("observed_at").and_then(Value::i64).is_none_or(|at| now - at > FRESH_S) {
        return Spendable::Unknown;
    }
    let enabled = c.get("enabled").and_then(Value::bool);
    let spend = c.str_at("spend").and_then(Spend::of_word).filter(|s| *s != Spend::Unknown);
    let balance = match c.get("balance") {
        Some(Value::Num(b)) => Some(*b),
        _ => None,
    };
    let unlimited = c.get("unlimited").and_then(Value::bool) == Some(true);
    let cap = c.get("cap").filter(|x| **x != Value::Null).map(Cap::of_feed);
    let capped = cap.is_some_and(|c| c.reached == Some(true) || c.remaining_percent.is_some_and(|p| p <= 0.0) || c.reached_type.is_some());
    if enabled == Some(false) || spend.is_some_and(|s| s != Spend::Auto) || (balance.is_some_and(|b| b <= 0.0) && !unlimited) || capped {
        Spendable::No
    } else if enabled == Some(true) && spend == Some(Spend::Auto) && (balance.is_some_and(|b| b > 0.0) || unlimited) {
        Spendable::Yes
    } else {
        Spendable::Unknown
    }
}

/// The row of account `profile` (`Codex`, `Codex N`) in the codex usage
/// feed `feed`.
fn row_of(feed: Option<&json::Value>, profile: u8) -> Option<&json::Value> {
    let name = if profile == 0 { "Codex".to_string() } else { format!("Codex {profile}") };
    feed?.get("accounts")?.arr().iter().find(|r| r.str_at("name") == Some(name.as_str()))
}

/// When account `profile`'s week was last read, by its own row of the
/// codex usage feed `body`: its `as_of_7d`, else its `collected_at`;
/// None where the feed has no such row or the row says neither.
pub(in crate::plugins) fn week_read_at(body: &str, profile: u8) -> Option<i64> {
    let feed = json::parse(body).ok();
    let row = row_of(feed.as_ref(), profile)?;
    let at = |k: &str| row.str_at(k).and_then(|t| marspot::cc_usage::parse_iso_utc(t.to_string()));
    at("as_of_7d").or_else(|| at("collected_at"))
}

/// What account `profile`'s wallet in the codex usage feed `body` says
/// of spending at `now`.
pub(in crate::plugins) fn wallet(body: Option<&str>, profile: u8, now: i64) -> Spendable {
    let feed = body.and_then(|b| json::parse(b).ok());
    spendable(row_of(feed.as_ref(), profile).and_then(|r| r.get("credits")), now)
}

/// `seconds` as `N min` under an hour, else `N h`.
fn age(seconds: i64) -> String {
    if seconds < 3600 { format!("{} min", seconds.max(0) / 60) } else { format!("{} h", seconds / 3600) }
}

/// Why a helper of `hours`, using `rate` of a week an hour, started on
/// account `profile` at `now` could spend paid credits, judged from the
/// codex usage feed `body`; None where it would not: its wallet, read
/// fresh, says it cannot spend, or its week, read fresh, has enough left
/// for those hours (`need`, never under 5%).  The week's age is the row's
/// own `collected_at`, never the feed's `generated_at`.  An account the
/// usage collector does not read (`polled` false) is never read fresh
/// again, and is said to be so.
pub(in crate::plugins) fn would_pay(body: Option<&str>, profile: u8, hours: f64, rate: f64, now: i64, polled: bool) -> Option<(Pays, String)> {
    use crate::plugins::claudecode::quota::Room;
    let feed = body.and_then(|b| json::parse(b).ok());
    let row = row_of(feed.as_ref(), profile);
    let credits = row.and_then(|r| r.get("credits"));
    let wallet = spendable(credits, now);
    if wallet == Spendable::No {
        return None;
    }
    let read_at = row.and_then(|r| r.str_at("collected_at")).and_then(|t| marspot::cc_usage::parse_iso_utc(t.to_string()));
    let usage = body.and_then(marspot::cc_usage::parse_codex);
    let read = crate::plugins::usage::for_helpers::codex_accounts(&[profile], usage, now);
    let week = read.rooms.first().and_then(|(_, room)| match room {
        Room::Known { util_7d: Some(w), .. } => Some(*w),
        _ => None,
    });
    let need = super::stop_paying::need(hours, rate);
    let fresh = read_at.is_some_and(|at| now - at <= FRESH_S);
    let (pays, why) = match (week, read_at) {
        (Some(used), Some(_)) if fresh && 1.0 - used >= need => return None,
        _ if !polled && !(fresh && week.is_some()) => {
            let why = "marspot cannot read this account's usage: it reads usage only through a Codex CLI that codex's own installer put in the account's home, and this home has none, so paid credits are not ruled out";
            return Some((Pays::Unreadable, why.to_string()));
        }
        (Some(_), Some(at)) if now - at > FRESH_S => (Pays::Stale, format!("its last reading is {} old, too old to rule out paid credits", age(now - at))),
        (None, _) | (_, None) => (Pays::Unread, "it has not been read yet, so paid credits are not ruled out".to_string()),
        (Some(used), Some(_)) if used >= SPENT => (Pays::Week, "its week is used up".to_string()),
        (Some(used), Some(_)) => {
            (Pays::Week, format!("{:.0}% of its week is left, under the {:.0}% a helper of {hours:.1} h needs", (1.0 - used) * 100.0, need * 100.0))
        }
    };
    let wallet_why = match (wallet, credits.and_then(|c| c.get("observed_at")).and_then(json::Value::i64)) {
        (Spendable::Yes, _) => "its credits would pay for the helper".to_string(),
        (_, Some(at)) if now - at > FRESH_S => format!("its credits' last reading is {} old, too old to rule them out", age(now - at)),
        (_, Some(_)) => "its credits' reading does not say they cannot pay".to_string(),
        (_, None) => "its credits have not been read yet".to_string(),
    };
    Some((pays, format!("{why}; {wallet_why}")))
}
