//! The ladder's routing evidence on the scan worker: the table's routing
//! decisions held until their outcome window has passed, what each scan
//! reads of the accounts and refusals for them, and one
//! `sched.gate.evidence` line per judged piece:
//! `kind=<pane|helper|badge|refused|dry|probe> verdict=<good|bad|none> why=<why> run=<n>/<ROUTE_RECORDS>`
//! followed by what it was judged on; `verdict=none why=unread` is a
//! decision not counted, nothing having been read of its accounts.

use marspot_agent::quota::EPS;
use marspot_agent::sched::level2::evidence::{self, Added, Reading, Refusal, Source, Verdict};
use marspot_agent::sched::level2::ladder::ROUTE_RECORDS;

use super::super::allocation_adapter::Allocation;
use super::super::allocation_inputs::Snapshot;
use super::super::allocation_route;
use super::{BIND_S, Exec};

fn today_word(t: Option<u8>) -> String {
    t.map_or("-".into(), |t| format!("P{t}"))
}

impl Exec {
    /// Routing evidence and refusals since the last scan, counted by the
    /// ladder.  A refusal of a pane the table placed short (no account
    /// had room for it) is expected, and the table does not model the
    /// five-hour window: neither counts against it.
    pub(super) fn count_routes(&mut self, a: &Allocation, snap: &Snapshot, refused: &[u64], log: &mut Vec<(&'static str, String)>) {
        self.count_evidence(snap, log);
        allocation_route::set_live(self.setting_live && self.ladder.routes_live());
        let placed = allocation_route::live_placed(snap.now);
        for sid in refused.iter().filter(|s| !snap.refused_five.contains(s)) {
            let Some(p) = snap.panes.iter().find(|p| p.sid == *sid) else { continue };
            let bound = a.last.get(sid).and_then(|l| l.bound_at);
            let hit = placed.iter().find(|(at, to, short)| !short && *to == p.profile && bound.is_some_and(|b| b >= *at && b - at <= BIND_S));
            if let Some((at, _, _)) = hit {
                let c = self.ladder.placed_refused(*at, snap.now);
                self.changed(c, log);
            }
        }
        self.placed_last(&allocation_route::take_placed_last(), log);
    }

    /// Live placements the table made on an account at its last percent
    /// while another had room, each a rollback.
    pub(super) fn placed_last(&mut self, ats: &[i64], log: &mut Vec<(&'static str, String)>) {
        for at in ats {
            let c = self.ladder.placed_last(*at);
            self.changed(c, log);
        }
    }

    /// One judged piece, counted and logged.
    pub(super) fn judged(&mut self, kind: Source, v: Verdict, detail: &str, now: i64, log: &mut Vec<(&'static str, String)>) {
        let c = self.ladder.evidence(kind, v, now, self.max());
        let verdict = if v.bad { "bad" } else { "good" };
        log.push(("sched.gate.evidence", format!("kind={} verdict={verdict} why={} run={}/{ROUTE_RECORDS} {detail}", kind.word(), v.why, self.ladder.route_run)));
        self.changed(c, log);
    }

    /// The probes and routing decisions since the last scan, this scan's
    /// readings for the decisions held, and those whose window is over.
    pub(super) fn count_evidence(&mut self, snap: &Snapshot, log: &mut Vec<(&'static str, String)>) {
        for wrong in allocation_route::take_noted() {
            self.judged(Source::Probe, evidence::probe(wrong), "class=plain", snap.now, log);
        }
        let mut dropped = 0;
        for d in allocation_route::take_decided() {
            let refusal = d.sid.filter(|_| d.kind == Source::Refused).and_then(|s| snap.panes.iter().find(|p| p.sid == s)?.refused_at);
            if self.held.add(d, refusal) == Added::Full {
                dropped += 1;
            }
        }
        // a refused pane is routed again on every scan while the cap is
        // full: logged when the number dropped per scan changes, not per scan
        if dropped != self.dropped {
            log.push(("sched.gate.evidence_dropped", format!("dropped={dropped} held={}", self.held.len())));
            self.dropped = dropped;
        }
        if self.held.is_empty() {
            return;
        }
        self.held.observe(&readings(snap), &refusals(snap));
        for (d, v) in self.held.due(snap.now) {
            let sid = d.sid.map_or("-".into(), |s| s.to_string());
            let detail = format!("sid={sid} table=P{} today={} at={}", d.table, today_word(d.today), d.at);
            match v {
                Some(v) => self.judged(d.kind, v, &detail, snap.now, log),
                None => log.push(("sched.gate.evidence", format!("kind={} verdict=none why={} run={}/{ROUTE_RECORDS} {detail}", d.kind.word(), evidence::UNREAD, self.ladder.route_run))),
            }
        }
    }
}

/// Each account as this scan read it: whether the restricted and the
/// plain class had run out.
fn readings(snap: &Snapshot) -> Vec<Reading> {
    snap.accounts
        .iter()
        .map(|a| {
            let q = a.reading(a.measured_at, 0.0);
            let week = !q.open || q.r <= EPS;
            Reading { id: a.profile, measured_at: a.measured_at, out: [week || q.f <= EPS, week] }
        })
        .collect()
}

/// Each pane's last refusal.  A refusal is not told apart by model: one
/// on an account marks it as not holding for either class.  That can
/// only judge an account worse than it was, the table's or today's.
/// A refusal counts only when it is newer than the start of the pane's
/// claude, and a switch starts a new one, so the pane's current account
/// is the one that refused.
fn refusals(snap: &Snapshot) -> Vec<Refusal> {
    snap.panes.iter().filter_map(|p| Some(Refusal { sid: p.sid, on: p.profile, at: p.refused_at? })).collect()
}
