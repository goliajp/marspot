//! What the executor does with one decision: rehearse it in the dry
//! run, or act on it once live; and the word to carry on to every
//! session told of a switch that is not coming.

use marspot_term::id_hash::IdMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use marspot_agent::sched::level2::evidence::{self, Source};
use marspot_agent::sched::level2::exec::{self, At, NOTICE_S, Watched, Would};
use marspot_agent::sched::level2::exec_gate::NOTICE_ANSWER_S;
use marspot_agent::sched::level2::ladder::Scope;
use marspot_agent::sched::level2::FableGuard;

use super::super::allocation_adapter::Allocation;
use super::super::allocation_inputs::{PaneIn, Snapshot};
use super::super::allocation_more::{Hold, attended};
use super::{CAP, DAY_S, Exec, Noticed, Order, Pending, Scan, Watch, handed, say};

impl Exec {
    /// Writes the record once, reads it back from the event log and
    /// decides again from it alone.  A rehearsed switch counts toward
    /// `C`, and as good evidence for `A`, when it replays and follows a
    /// rehearsed notice by the notice's minute; a record of either kind
    /// that does not replay starts the count again and is bad evidence.
    #[allow(clippy::too_many_arguments)] // one decision and what it was made from
    pub(super) fn rehearse(&mut self, a: &mut Allocation, p: &PaneIn, w: &Watch, watched: &Watched, b: &At, would: Would, running: &str, log: &mut Vec<(&'static str, String)>) {
        let kind = match would {
            Would::Wait => return,
            Would::Switch => "would_switch",
            Would::Notify => "would_notify",
        };
        if let Some(at) = self.written.check((w.sid, w.from, w.to, kind), b.at) {
            // after a restart the notice is known only from its record:
            // without it the switch after it would never be rehearsed
            if kind == "would_notify" && !self.noticed.get(&w.sid).is_some_and(|n| n.to == w.to) {
                self.noticed.insert(w.sid, Noticed::new(w.from, w.to, at, false));
            }
            return;
        }
        let head = format!("to=P{} ", w.to);
        a.event(b.at, w.sid, kind, Some(p.profile), p.class, format!("{head}{} running={running}", exec::record(watched, b, would)), log);
        let kept = a.events.read_since(b.at, b.at).into_iter().rev().find(|e| e.sid == w.sid && e.kind == kind && e.detail.starts_with(&head));
        let same = kept.and_then(|e| exec::replay(&e.detail)) == Some(true);
        if !same {
            log.push(("sched.exec.replay_mismatch", format!("sid={} {kind}", w.sid)));
        }
        let paired = watched.noticed_at.is_some_and(|n| b.at - n >= NOTICE_S);
        if let Some(v) = evidence::rehearsal(would == Would::Switch, same, paired) {
            self.judged(Source::Dry, v, &format!("sid={} to=P{} decided={}", w.sid, w.to, would.word()), b.at, log);
        }
        match would {
            Would::Switch => {
                self.ladder.dry_record(same, paired);
                self.noticed.remove(&w.sid);
            }
            _ if !same => self.ladder.dry_record(false, false),
            _ => {}
        }
        if would == Would::Notify {
            self.noticed.insert(w.sid, Noticed::new(w.from, w.to, b.at, false));
        }
    }

    /// Switches made, ordered, on their way or held by a notice today,
    /// other than `sid`'s, that the fleet's daily limit counts: an exempt
    /// one is not, as the planner counts them.
    pub(super) fn today(&self, sid: u64, now: i64) -> usize {
        let held = self.noticed.iter().filter(|(s, n)| **s != sid && n.sent && !n.exempt).count();
        let on_way = self.pending.iter().map(|x| &x.order).chain(self.landing.iter().map(|x| &x.0)).filter(|o| !o.exempt).count();
        self.counted.iter().filter(|at| now - **at < DAY_S).count() + on_way + held
    }

    #[allow(clippy::too_many_arguments)] // one decision and what it acts on
    pub(super) fn act(&mut self, a: &mut Allocation, p: &PaneIn, w: &Watch, now: i64, attended: bool, hold: Hold, would: Would, day_cap: usize, running: &str, log: &mut Vec<(&'static str, String)>) -> Option<Order> {
        // taken over since the last scan: the refusal path's, never ordered or told again
        if handed::is_handed(w.sid) {
            return None;
        }
        let told = self.noticed.get(&w.sid).filter(|n| n.sent && n.to == w.to).map(|n| (n.at, n.delivered.load(Ordering::Relaxed)));
        if self.ladder.executes() == Some(Scope::Unattended) {
            if attended {
                // a session already told is told the switch is not coming
                if told.is_some() {
                    self.call_off(a, p, w.to, hold.claude_pid, "attended", now, log);
                }
                return None;
            }
            // a notice holds its place in the day; an exempt switch takes none
            if told.is_none() && !w.w.exempt && self.today(w.sid, now) >= day_cap {
                return None;
            }
        }
        match would {
            Would::Wait => None,
            Would::Switch => {
                let Some((at, true)) = told else {
                    self.call_off(a, p, w.to, hold.claude_pid, "undelivered", now, log);
                    return None;
                };
                if self.pending.len() >= CAP {
                    return None;
                }
                self.noticed.remove(&w.sid);
                self.answered(w.sid);
                let order = Order { sid: w.sid, from: w.from, to: w.to, noticed_at: Some(at), exempt: w.w.exempt };
                self.pending.push(Pending { order, at: now });
                a.event(now, w.sid, "switch", Some(p.profile), p.class, format!("to=P{} ordered noticed_s={} running={running}", w.to, now - at), log);
                log.push(("sched.switch.order", format!("sid={} P{} → P{} account=P{} noticed_s={} running={running}", w.sid, p.number, w.to, w.from, now - at)));
                Some(order)
            }
            Would::Notify => {
                self.notify(a, p, w, now, hold.claude_pid, log);
                None
            }
        }
    }

    /// The session is told it moves in `NOTICE_S`; a notice of another
    /// target it had is answered by this one.
    fn notify(&mut self, a: &mut Allocation, p: &PaneIn, w: &Watch, now: i64, claude_pid: i32, log: &mut Vec<(&'static str, String)>) {
        if let Some(was) = self.noticed.get(&w.sid).filter(|n| n.sent && n.to != w.to).map(|n| n.to) {
            if !handed::untell(w.sid) {
                return;
            }
            self.answered(w.sid);
            a.event(now, w.sid, "switch", Some(p.profile), p.class, format!("to=P{was} cancelled why=retargeted told=1"), log);
            log.push(("sched.switch.cancelled", format!("sid={} P{} → P{was} account=P{} why=retargeted told=1", w.sid, p.number, p.profile)));
        }
        let n = Noticed { exempt: w.w.exempt, ..Noticed::new(w.from, w.to, now, true) };
        say::notice(w.sid, claude_pid, p.number, w.to, Arc::clone(&n.delivered));
        handed::tell(handed::Told { sid: w.sid, from: w.from, to: w.to, at: now, delivered: Arc::clone(&n.delivered) });
        self.noticed.insert(w.sid, n);
        if self.notices.len() >= CAP {
            self.notices.pop_front();
        }
        self.notices.push_back((now, false, w.sid));
        a.event(now, w.sid, "told", Some(p.profile), p.class, format!("to=P{} switch_in_s={NOTICE_S}", w.to), log);
    }

    /// A switch the session may have been told of is called off: it is
    /// told to carry on, its notice is answered and the plan pins it.
    #[allow(clippy::too_many_arguments)] // the pane, the switch and why
    pub(super) fn call_off(&mut self, a: &mut Allocation, p: &PaneIn, to: u8, claude_pid: i32, why: &str, now: i64, log: &mut Vec<(&'static str, String)>) {
        if !handed::untell(p.sid) {
            return;
        }
        // a notice the inbox never took is called off in silence
        let told = self.noticed.remove(&p.sid).is_some_and(|n| n.heard());
        if told {
            say::carry_on(p.sid, claude_pid, p.number);
        }
        self.answered(p.sid);
        self.cancelled.push(p.sid);
        a.event(now, p.sid, "switch", Some(p.profile), p.class, format!("to=P{to} cancelled why={why} told={}", u8::from(told)), log);
    }

    pub(super) fn answered(&mut self, sid: u64) {
        for n in self.notices.iter_mut().filter(|n| n.2 == sid) {
            n.1 = true;
        }
    }

    /// A session told of a switch the plan no longer holds or no longer
    /// holds open (one read back after a start keeps it, and one the
    /// refusal path holds is left to it), whose pane left the account it
    /// was to leave, or whose deadline and typing grace passed while the
    /// usage feed was out, is told to carry on.
    pub(super) fn answer_gone(&mut self, a: &mut Allocation, watches: &[Watch], holds: &IdMap<u64, Hold>, snap: &Snapshot, log: &mut Vec<(&'static str, String)>) {
        // a window moved past now is never watched until it opens again,
        // so the switch its notice promised would not come in its minute
        let planned = |sid: u64, n: &Noticed| n.kept || watches.iter().any(|w| w.sid == sid && w.to == n.to && w.w.open_at <= snap.now);
        // without the usage feed no pane is listed, which says nothing of where they are
        let still_on = |sid: u64, n: &Noticed| snap.feed_at.is_none() || snap.panes.iter().any(|p| p.sid == sid && p.profile == n.from);
        // a pane the refusal path holds is left to it: it takes the notice over
        let refusals = |sid: u64| snap.panes.iter().any(|p| p.sid == sid && handed::refusals(p));
        let late = |n: &Noticed| snap.feed_at.is_none() && snap.now - n.at >= NOTICE_ANSWER_S;
        let mut gone: Vec<(u64, Noticed, &str)> = self
            .noticed
            .iter()
            .filter_map(|(sid, n)| match (planned(*sid, n), still_on(*sid, n)) {
                (_, false) => Some((*sid, n.clone(), "moved_elsewhere")),
                (false, true) if !refusals(*sid) => Some((*sid, n.clone(), "no_longer_planned")),
                _ if late(n) => Some((*sid, n.clone(), "feed_gap")),
                _ => None,
            })
            .collect();
        marspot_sort::by_key(&mut gone, |g| g.0);
        for (sid, n, why) in gone.into_iter().filter(|g| handed::untell(g.0)) {
            self.noticed.remove(&sid);
            if n.sent {
                self.tell_carry_on(a, sid, (n.from, n.to), holds, snap, why, n.heard(), log);
            }
        }
    }

    /// Every session told of a switch is told to carry on: the executor
    /// stopped acting.
    pub(super) fn answer_all(&mut self, a: &mut Allocation, holds: &IdMap<u64, Hold>, snap: &Snapshot, why: &str, log: &mut Vec<(&'static str, String)>) {
        // one the refusal path took over stays for its next scan
        let mut told: Vec<(u64, u8, u8, bool)> = self.noticed.iter().filter(|(s, n)| n.sent && handed::untell(**s)).map(|(s, n)| (*s, n.from, n.to, n.heard())).collect();
        marspot_sort::all(&mut told);
        self.noticed.retain(|s, n| n.sent && told.iter().all(|t| t.0 != *s));
        for (sid, from, to, heard) in told {
            self.tell_carry_on(a, sid, (from, to), holds, snap, why, heard, log);
        }
    }

    /// The switch of `sid` from `ft.0` to `ft.1` is called off after its
    /// notice: the session is told to carry on, and a `switch` fact says
    /// so, so that a start does not read the notice back as live.
    #[allow(clippy::too_many_arguments)] // the pane, the switch and why
    pub(super) fn tell_carry_on(&mut self, a: &mut Allocation, sid: u64, ft: (u8, u8), holds: &IdMap<u64, Hold>, snap: &Snapshot, why: &str, heard: bool, log: &mut Vec<(&'static str, String)>) {
        let (from, to) = ft;
        let pane = snap.panes.iter().find(|p| p.sid == sid);
        // a session that never received the notice is not told anything
        let number = pane.map_or(from, |p| p.number);
        let told = heard && holds.get(&sid).map(|h| say::carry_on(sid, h.claude_pid, number)).is_some();
        let class = pane.map_or(crate::plugins::allocation::Class::Plain, |p| p.class);
        a.event(snap.now, sid, "switch", Some(pane.map_or(from, |p| p.profile)), class, format!("to=P{to} cancelled why={why} told={}", u8::from(told)), log);
        log.push(("sched.switch.cancelled", format!("sid={sid} P{number} → P{to} account=P{from} why={why} told={}", u8::from(told))));
        self.answered(sid);
    }

    /// At E under strict protection: each wait the plan would impose,
    /// written once as a `would_wait` fact; one that would hold an
    /// attended pane is recorded by the ladder.
    pub(super) fn rehearse_waits(&mut self, a: &mut Allocation, snap: &Snapshot, holds: &IdMap<u64, Hold>, s: &Scan, log: &mut Vec<(&'static str, String)>) {
        if !self.ladder.protects() || s.lim.fable != FableGuard::Strict {
            return;
        }
        for sid in s.waits {
            let Some(p) = snap.panes.iter().find(|p| p.sid == *sid) else { continue };
            if self.written.check((*sid, p.profile, p.profile, "would_wait"), snap.now).is_some() {
                continue;
            }
            let (_, attended) = moment(a, p, holds.get(sid).copied().unwrap_or_default(), snap.now);
            a.event(snap.now, *sid, "would_wait", Some(p.profile), p.class, format!("attended={}", u8::from(attended)), log);
            if attended {
                self.ladder.waited_attended();
                log.push(("sched.exec.wait_attended", format!("sid={sid} P{}", p.profile)));
            }
        }
    }
}

/// Now, the pane's last keystroke, and whether someone is with it.
pub(super) fn moment(a: &Allocation, p: &PaneIn, hold: Hold, now: i64) -> (At, bool) {
    let open = p.transcript.as_deref().map(|t| a.open_of(t, hold.child.unwrap_or(true), now)).unwrap_or_default();
    (At { at: now, typed_at: hold.typed_at }, attended(hold.focus, open.prompt_at, now))
}
