//! Keeping kimi panes on accounts that can answer, by the rules the
//! Claude panes go by.
//!
//! An account is out when the usage feed shows a window spent, or when
//! a pane's turn failed there with the quota error and the window that
//! was about has not renewed.  A pane on such an account moves to
//! another once it is not in the middle of a turn; where to, and when
//! to wait instead, is Claude's `next_move`.  A pane that is working
//! on an account one step from out is told so through its inbox, which
//! kimi's hook hands it when the turn ends.
//!
//! What panes were refused and what they were told is kept on disk: a
//! restart of the shell must not send a pane back to an account that
//! refused one an hour ago.
//!
//! `kimi.allocation` adds the shared allocation (`alloc`), the monthly
//! window and paid use (`extra`).  `off` leaves all of the above as it
//! is; `dryrun` only writes what the allocation would do; `live` lays
//! the month and paid use over the accounts, sends a pane that has to
//! move where the allocation says, and moves resting panes as it plans.

use marspot_term::id_hash::IdMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use marspot::cc_usage::CcUsage;
use marspot::settings::AgentAllocation;
use marspot_peer::registry::{Agent, Status};

use super::alloc::{Decision, KimiAlloc};
use super::alloc_wire::{must_move_to, rooms_for};
use super::extra::{self, Extras};
use super::{accounts, quota, KimiPlugin, PaneKimi};
use crate::plugins::claudecode::heads_up;
use crate::plugins::claudecode::quota::{helper_pick, next_move, Move, Refusal, Room, Situation};
use crate::plugins::claudecode::with_helpers::{account_changed, AccountChanged, HelperRoles};
use crate::plugins::claudecode::rooms::unix_now;
use crate::plugins::claudecode::seen::Seen;
use crate::plugins::{handoff, LogLevel, PluginHost};
use marspot_agent::switch::rules::{Leave, Row};

const REFUSED_FILE: &str = "refused.tsv";
const HEADS_UP_FILE: &str = "heads_up.tsv";
/// How old the feed and the list of accounts may be.  Both are files;
/// neither is read on every tick.
const READ_EVERY: Duration = Duration::from_secs(10);
/// How long a move is taken to be on its way: the pane reads as being
/// on the account it left until the new kimi is up.
const LANDING: Duration = Duration::from_secs(180);

/// What has been done for a pane while its account has been out.
struct Tally {
    moves: u8,
    moved: Option<(Instant, u8)>,
    hold_said: Option<&'static str>,
}

#[derive(Default)]
pub(super) struct Balance {
    pub(super) refused: Seen,
    told: heads_up::Ledger,
    tallies: IdMap<u64, Tally>,
    pub(super) usage: Option<CcUsage>,
    /// The accounts a pane can be moved to.
    targets: Vec<(u8, PathBuf)>,
    read_at: Option<Instant>,
    /// Read only while `kimi.allocation` is not `off`.
    pub(super) extras: Extras,
    paying: extra::Paying,
    pub(super) alloc: Option<KimiAlloc>,
    /// The accounts last logged as shut by the month or paid use.
    pub(super) shut_said: Vec<(u8, extra::Shut)>,
    /// The feed's accounts in the account model, as last logged.
    accounts: Vec<marspot_agent::types::account::Account>,
    /// Which accounts each pane can go to in its permission mode.
    keeps: super::keep::Keeps,
}

impl Balance {
    /// The pane's session took the heads-up about the account it is on.
    pub(super) fn told(&self, sid: u64, profile: u8) -> bool {
        self.told.get(&sid).is_some_and(|h| h.landed_on(profile))
    }

    pub(super) fn load(&mut self, host: &dyn PluginHost) {
        let Ok(dir) = host.state_dir() else { return };
        if let Ok(text) = std::fs::read_to_string(dir.join(REFUSED_FILE)) {
            self.refused = Seen::decode(&text);
        }
        if let Ok(text) = std::fs::read_to_string(dir.join(HEADS_UP_FILE)) {
            self.told = heads_up::Ledger::decode(&text);
        }
    }

    fn persist(&mut self, host: &dyn PluginHost) {
        for (file, text) in [(REFUSED_FILE, self.refused.changed()), (HEADS_UP_FILE, self.told.changed())] {
            let Some(text) = text else { continue };
            let Ok(dir) = host.state_dir() else { continue };
            if let Err(e) = std::fs::write(dir.join(file), text) {
                host.log(LogLevel::Warn, "quota.persist_failed", &format!("{file}: {e}"));
            }
        }
    }

    fn read(&mut self, now: bool, mode: AgentAllocation, at: i64) {
        if !now && self.read_at.is_some_and(|at| at.elapsed() < READ_EVERY) {
            return;
        }
        self.read_at = Some(Instant::now());
        self.usage = marspot::kimi_usage::read();
        self.targets = handoff::signed_in(handoff::Agent::Kimi);
        let (extras, feed_at) = if mode == AgentAllocation::Off { (Extras::default(), None) } else { extra::read_dated() };
        if let Some(feed_at) = feed_at {
            let accounts = super::account::accounts(&extras, feed_at, at);
            if accounts != self.accounts {
                for a in &accounts {
                    marspot::lx_info!("kimi.accounts", &a.to_string());
                }
                self.accounts = accounts;
            }
        }
        self.extras = extras;
        self.paying.carry(&mut self.extras, at);
    }

    /// `rooms` without the accounts pane `sid` would start on in a mode
    /// asking less than it is in, and those accounts: a move there is
    /// not made, so it is not weighed, counted down or counted.
    fn keepable(&mut self, host: &dyn PluginHost, sid: u64, pane: &PaneKimi, current: u8, rooms: Vec<(u8, Room)>) -> (Vec<(u8, Room)>, Vec<u8>) {
        let mut dropped = Vec::new();
        let rooms = rooms
            .into_iter()
            .filter(|(n, _)| {
                let Some((_, home)) = self.targets.iter().find(|(t, _)| t == n).filter(|_| *n != current) else { return true };
                let kept = self.keeps.check(host, sid, pane, (*n, home)).is_ok();
                if !kept {
                    dropped.push(*n);
                }
                kept
            })
            .collect();
        (rooms, dropped)
    }

    /// The account numbers a pane on `current` is weighed among.
    pub(super) fn numbers(&self, current: Option<u8>) -> Vec<u8> {
        let mut numbers: Vec<u8> = self.targets.iter().map(|(n, _)| *n).collect();
        if let Some(c) = current.filter(|c| !numbers.contains(c)) {
            numbers.push(c);
        }
        numbers
    }
}

/// The inbox of the kimi with this pid, from the sessions registry.
fn inbox_of(kimi_pid: i32) -> Option<String> {
    let ours = |e: &marspot_peer::registry::Entry| e.ours && e.agent == Some(Agent::Kimi) && e.agent_pid == Some(kimi_pid);
    marspot_peer::peers::live_entries().into_iter().find(ours)?.socket
}

impl KimiPlugin {
    /// One pass over the kimi panes: take in new refusals, move the
    /// panes whose account is out, tell the working ones whose account
    /// is about to be.
    pub(super) fn keep_on_usable_accounts(&mut self, host: &dyn PluginHost) {
        let now = unix_now();
        let mut news = false;
        for (sid, pane) in &self.panes {
            let Some(failure) = pane.facts.as_ref().and_then(|f| f.failure.as_ref()).filter(|f| quota::is_quota(f)) else { continue };
            let account = pane.profile.unwrap_or(0);
            let window = accounts::refused_window(self.balance.usage.as_ref(), account, now);
            // the service knew whose quota it was, whatever the feed says
            // of the login: a home on an API key has no login file
            let refusal = Refusal { at: failure.at, model: String::new(), logged_out: false, window };
            if self.balance.refused.note(account, &refusal) {
                host.log(LogLevel::Info, "quota.refused", &format!("sid={sid}: account {account} refused a turn at {}", failure.at));
                news = true;
                if let Some(a) = self.balance.alloc.as_mut() {
                    a.refused(now, *sid, account, failure.at);
                }
            }
        }
        let mode = marspot::settings::get().kimi_allocation;
        if !self.panes.is_empty() {
            self.balance.read(news, mode, now);
        }
        let panes: Vec<(u64, PaneKimi)> = self.panes.iter().map(|(sid, p)| (*sid, p.clone())).collect();
        // an idle plugin does not walk the process table
        let roles = if self.panes.is_empty() { HelperRoles::default() } else { HelperRoles::of_observation(&crate::observe::shared().latest()) };
        let decisions = self.allocate(host, mode, now, &roles);
        for (sid, pane) in panes {
            let core = decisions.iter().find(|d| d.sid == sid);
            self.judge(host, sid, &pane, now, roles.is_helper(sid), (mode, core));
        }
        let b = &mut self.balance;
        b.tallies.retain(|sid, t| self.panes.contains_key(sid) || t.moved.is_some_and(|(at, _)| at.elapsed() < LANDING));
        b.told.retain(|sid, _| self.panes.contains_key(sid));
        b.keeps.retain(|sid| self.panes.contains_key(&sid));
        b.persist(host);
    }

    fn judge(&mut self, host: &dyn PluginHost, sid: u64, pane: &PaneKimi, now: i64, helper: bool, (mode, core): (AgentAllocation, Option<&Decision>)) {
        let b = &mut self.balance;
        let current = pane.profile.unwrap_or(0);
        let numbers = b.numbers(Some(current));
        let rooms = rooms_for(mode, accounts::rooms(&numbers, b.usage.as_ref(), &b.refused, now), &b.extras, now);
        let Some((_, here)) = rooms.iter().find(|(n, _)| *n == current) else { return };
        let status = pane.facts.as_ref().map(|f| f.status);
        let on_its_way = |t: &Tally| t.moved.filter(|(at, to)| *to != current && at.elapsed() < LANDING).map(|(_, to)| to);
        if b.told.get(&sid).is_some_and(|h| h.renewed_on(current, here, None)) {
            b.told.remove(&sid);
        }
        if !here.refused_for(None) {
            if b.tallies.get(&sid).is_some_and(|t| on_its_way(t).is_none()) {
                b.tallies.remove(&sid);
            }
            let resting = core.filter(|d| mode == AgentAllocation::Live && d.why.resting() && status == Some(Status::Idle) && pane.session.is_some());
            match resting.cloned() {
                Some(d) => self.move_resting(host, pane, now, current, &d),
                None => self.heads_up(host, sid, pane, &rooms, current, status),
            }
            return;
        }
        // a turn that is running may yet be answered; one that failed
        // for quota has ended, whatever else the record says
        let failed = pane.facts.as_ref().and_then(|f| f.failure.as_ref()).is_some_and(quota::is_quota);
        if pane.session.is_none() || !(failed || status == Some(Status::Idle)) {
            return;
        }
        let (rooms, dropped) = b.keepable(host, sid, pane, current, rooms);
        let tally = b.tallies.entry(sid).or_insert_with(|| Tally { moves: 0, moved: None, hold_said: None });
        let decision = next_move(&Situation {
            rooms: &rooms,
            current,
            needs_model: None,
            moves_this_episode: tally.moves,
            last_target: on_its_way(tally),
            since_last_move: tally.moved.map(|(at, _)| at.elapsed()),
        });
        // a helper goes by the rule for helpers, as when it was started
        let feed_at = b.usage.as_ref().map_or(0, |u| u.generated_at);
        let refusal = failed || accounts::refused(b.usage.as_ref(), &b.refused, current, now);
        let decision = if helper { helper_pick::helper_move(helper_pick::Pool::Kimi, feed_at, decision, &rooms, current, None) } else { must_move_to(mode, decision, core, current, refusal) };
        let elsewhere = rooms.iter().any(|(n, r)| *n != current && !r.refused_for(None));
        let decision = match decision {
            // the allocation's pick, or nowhere left once those are dropped
            Move::To(n) if dropped.contains(&n) => Move::Hold(super::keep::HOLD),
            Move::Hold(_) if !dropped.is_empty() && !elsewhere => Move::Hold(super::keep::HOLD),
            d => d,
        };
        let decision = match decision {
            Move::To(n) => match self.may_go(host, sid, Row::D1, (current, n)) {
                Some(permit) => Ok((n, permit)),
                None => return,
            },
            Move::Hold(why) => Err(why),
        };
        let tally = self.balance.tallies.get_mut(&sid).expect("entered above");
        match decision {
            Err(why) => {
                if tally.hold_said != Some(why) {
                    tally.hold_said = Some(why);
                    host.log(LogLevel::Info, "quota.stay", &format!("sid={sid}: stays on account {current}, which is out: {why}"));
                }
            }
            Ok((n, permit)) => {
                let why = if failed { "the account's quota is used up" } else { "the usage feed shows a window spent" };
                host.log(LogLevel::Info, "quota.move", &format!("sid={sid}: account {current} is out ({why}); moving to profile {n}"));
                if !self.hand_off(host, sid, pane, (handoff::Agent::Kimi, n), Leave::Unasked(permit)) {
                    return;
                }
                let tally = self.balance.tallies.get_mut(&sid).expect("entered above");
                tally.moves += 1;
                tally.moved = Some((Instant::now(), n));
                tally.hold_said = None;
                self.note_moved(now, current, core.filter(|d| d.to == n && mode == AgentAllocation::Live));
                if helper {
                    account_changed(AccountChanged { sid, agent: "kimi", from: current, to: n, at: now });
                }
            }
        }
    }
}

impl KimiPlugin {
    /// Tell a working pane once per week that its account is one step
    /// from out, when another account has room.
    fn heads_up(&mut self, host: &dyn PluginHost, sid: u64, pane: &PaneKimi, rooms: &[(u8, Room)], current: u8, status: Option<Status>) {
        let b = &mut self.balance;
        let Some((_, here)) = rooms.iter().find(|(n, _)| *n == current) else { return };
        let working = matches!(status, Some(Status::Busy | Status::Waiting));
        let elsewhere = rooms.iter().any(|(n, r)| *n != current && !r.refused_for(None));
        let week = here.reset_7d();
        if working && elsewhere && heads_up::nearly_out(here, None) && !b.told.get(&sid).is_some_and(|h| h.is_for(current, week)) {
            host.log(LogLevel::Info, "quota.heads_up", &format!("sid={sid}: account {current} is nearly out; telling it"));
            let delivered = Arc::new(AtomicBool::new(false));
            let kimi_pid = pane.proc.pid;
            // the handoff after the move asks a told pane to go on
            let body = heads_up::body(current, true);
            heads_up::send_to(sid, current, body, Arc::clone(&delivered), "kimi.quota.heads_up", move || inbox_of(kimi_pid));
            b.told.insert(sid, heads_up::Sent { profile: current, week, delivered });
        }
    }

    /// Live: a resting pane the allocation plans elsewhere is handed to
    /// a new session there.
    fn move_resting(&mut self, host: &dyn PluginHost, pane: &PaneKimi, now: i64, current: u8, d: &Decision) {
        let b = &mut self.balance;
        if b.keepable(host, d.sid, pane, current, vec![(d.to, Room::Unknown)]).0.is_empty() {
            return;
        }
        let Some(permit) = self.may_go(host, d.sid, Row::D2, (current, d.to)) else { return };
        host.log(LogLevel::Info, "kimi.alloc.moving", &format!("sid={}: resting on account {current}; moving to profile {} ({})", d.sid, d.to, d.why.word()));
        if self.hand_off(host, d.sid, pane, (handoff::Agent::Kimi, d.to), Leave::Unasked(permit)) {
            self.note_moved(now, current, Some(d));
        }
    }

    fn note_moved(&mut self, now: i64, from: u8, d: Option<&Decision>) {
        if let (Some(d), Some(a)) = (d, self.balance.alloc.as_mut()) {
            a.moved(now, from, d);
        }
    }
}
