//! What a calibration reads off a run, and the run's side of it: the
//! accounts sampled at given moments, every moment an account ran out,
//! and recorded moves played as they happened (the `actual` policy).
//! None of it is in the digest; a run given no moves and no moments
//! runs as before.  Also where a pane no row places goes at birth.

use super::Run;
use crate::quota::Class;
use crate::quota::choose::Mover;
use crate::quota::speed::{PaneUse, default_rate};
use crate::sched::drive::{clock, today};
use crate::sched::sim::acct::KAPPA;
use crate::sched::sim::fleet;
use crate::sched::sim::obs;
use crate::sched::sim::price::Price;
use crate::sched::sim::state::Ev;

const EPS: f64 = 1e-12;

/// One account as sampled: week and window left (weeks), and what it
/// served since the run began from the week and from the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub id: u8,
    pub w: f64,
    pub v: f64,
    pub served: [f64; 2],
}

/// What the record says of a pane open when a run starts, simulated
/// seconds (before 0 for what came before): first seen, its use in the
/// window speeds are measured over (`[Fable, other]` weeks), its last
/// binding, the account it left and when, its resting moves.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct History {
    pub sid: u64,
    pub watched: i64,
    pub uses: Vec<(i64, [f64; 2])>,
    pub bound_at: Option<i64>,
    pub left: Option<(u8, i64)>,
    pub rest_moves: Vec<i64>,
}

/// What the record says of the fleet's moves before a run: today's
/// rule's moves counted against the day, and against the hourly band.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Before {
    pub panes: Vec<History>,
    pub day: Vec<i64>,
    pub band: Vec<i64>,
}

#[derive(Clone, Debug, Default)]
pub struct Record {
    /// The accounts at each moment asked for, by moment.
    pub probes: Vec<(i64, Vec<Sample>)>,
    /// Each moment an account ran out or had some again: account, when,
    /// the window (else the week), out.
    pub outs: Vec<(u8, i64, bool, bool)>,
    /// Per account, whether its week and its window are out now.
    out: Vec<[bool; 2]>,
}

impl Run<'_> {
    pub(super) fn seed_record(&mut self) {
        for (k, p) in self.cfg.script.panes.iter().enumerate() {
            if let Some(first) = self.cfg.script.states.get(&p.sid).and_then(|v| v.first()) {
                self.st.q.push(first.0, Ev::State(k, 0));
            }
        }
        for (i, m) in self.cfg.moves.iter().enumerate() {
            self.st.q.push(m.0, Ev::Moved(i));
        }
        for (i, at) in self.cfg.probes.iter().enumerate() {
            self.st.q.push(*at, Ev::Probe(i));
        }
        for (i, x) in self.cfg.rebinds.iter().enumerate() {
            self.st.q.push(x.0, Ev::Rebind(i));
        }
        for (i, x) in self.cfg.feeds.iter().enumerate() {
            self.st.q.push(x.0, Ev::Feed(i));
        }
        for (i, x) in self.cfg.sets.iter().enumerate() {
            self.st.q.push(x.0, Ev::Set(i));
        }
        self.rec.out = vec![[false; 2]; self.st.windowed.len()];
        if let Some(sh) = self.cfg.shadow {
            for (t, _) in &sh.looks {
                self.st.q.push(*t, Ev::Look);
            }
            self.drv.shadow = Some(sh.clone());
        }
        if let Some(b) = self.cfg.before {
            self.st.day_moves = b.day.clone();
            self.drv.seed_today(&b.day, &b.band);
        }
    }

    /// A pane open as the run starts takes what the record says of it.
    pub(super) fn history(&mut self, k: usize, t: i64) {
        let Some(h) = self.cfg.before.and_then(|b| b.panes.iter().find(|h| h.sid == self.st.panes[k].sid)) else { return };
        let p = &mut self.st.panes[k];
        p.used = PaneUse::default();
        p.used.watched(h.watched);
        if let Some(sh) = self.cfg.shadow.filter(|sh| !sh.uses.is_empty()) {
            p.live_upto = i64::MIN;
            sh.feed(p, t);
        }
        for (at, u) in h.uses.iter().filter(|_| self.cfg.shadow.is_none_or(|sh| sh.uses.is_empty())) {
            for (c, class) in [Class::Restricted, Class::Plain].into_iter().enumerate() {
                if u[c] > 0.0 {
                    p.used.add(*at, class, u[c]);
                }
            }
        }
        p.bound_at = h.bound_at.or(p.bound_at);
        p.left = h.left;
        p.rest_moves = h.rest_moves.clone();
    }

    /// The accounts at probe `i`: a copy of the fleet is run up to it.
    /// Running the fleet itself up to it would split its span there, and
    /// the split (a pane's context grows in whole tokens a span, its last
    /// reply moves to the probe) changes what a policy reads and decides.
    pub(super) fn probe(&mut self, t: i64) {
        let mut st = self.st.look();
        let mut scratch = Price::new(self.price.params, self.price.shares, st.windowed.len(), 1);
        fleet::advance(&mut st, self.cfg.script, t, &mut scratch);
        let accounts = st.windowed.iter().zip(&st.served).map(|(a, s)| Sample { id: a.id, w: a.w, v: a.v, served: *s }).collect();
        self.rec.probes.push((t, accounts));
    }

    /// A recorded move: the pane goes where the record says, at no price.
    pub(super) fn moved(&mut self, i: usize, t: i64) {
        let (_, sid, to) = self.cfg.moves[i];
        let Some(k) = self.st.ix(sid) else { return };
        let p = &mut self.st.panes[k];
        if !p.alive || p.on == to {
            return;
        }
        p.left = Some((p.on, t));
        p.on = to;
        p.bound_at = Some(t);
        // beside the record a resting move of its counts as the rule's own
        if self.cfg.shadow.is_some_and(|sh| sh.resting_move(t, sid)) {
            p.rest_moves.push(t);
            p.rebalanced_at = Some(t);
        }
        self.drv.log.push((t, "sim.actual", format!("sid={sid} to={to}")));
    }

    /// Whether pane `k` rests at its birth at `t`: as its last state row
    /// up to `t` says, else as a pane with none (resting).
    pub(super) fn rests_at(&self, k: usize, t: i64) -> bool {
        let Some(v) = self.cfg.script.states.get(&self.cfg.script.panes[k].sid) else { return true };
        v.iter().rev().find(|x| x.0 <= t).is_none_or(|x| x.1)
    }

    /// Pane `k`'s state row `i`: it rests or goes busy, as the shell had it.
    pub(super) fn state(&mut self, k: usize, i: usize) {
        let v = &self.cfg.script.states[&self.cfg.script.panes[k].sid];
        if self.st.panes[k].alive {
            self.st.panes[k].set_resting(v[i].1, v[i].0);
        }
        if let Some(n) = v.get(i + 1) {
            self.st.q.push(n.0, Ev::State(k, i + 1));
        }
    }

    /// A pane bound again after the shell started anew: what it had
    /// measured of it and where it came from are gone, as in the shell.
    pub(super) fn rebind(&mut self, i: usize, t: i64) {
        let Some(k) = self.st.ix(self.cfg.rebinds[i].1) else { return };
        let p = &mut self.st.panes[k];
        if !p.alive {
            return;
        }
        p.used = PaneUse::default();
        p.used.watched(t);
        p.bound_at = Some(t);
        p.left = None;
        let class = if p.fable_main { Class::Restricted } else { Class::Plain };
        let (f, n, known) = default_rate(class);
        p.speed = (f * self.cfg.bias, n * self.cfg.bias, known);
        // the shell started anew reads its own use lines back
        if let Some(sh) = self.cfg.shadow.filter(|sh| !sh.uses.is_empty()) {
            p.live_upto = i64::MIN;
            sh.feed(p, t);
        }
    }

    /// An account as recorded after a reset.
    pub(super) fn set(&mut self, i: usize) {
        let (_, id, w, v) = self.cfg.sets[i];
        if let Some(j) = self.st.windowed_ix(id) {
            (self.st.windowed[j].w, self.st.windowed[j].v) = (w.clamp(0.0, 1.0), v.clamp(0.0, KAPPA));
            self.st.out_at[j] = None;
        }
    }

    /// The accounts that ran out at `t` or have some again.
    pub(super) fn note_outs(&mut self, t: i64) {
        for (j, a) in self.st.windowed.iter().enumerate() {
            for (c, left) in [a.w, a.phi()].into_iter().enumerate() {
                let out = left <= EPS;
                if out != self.rec.out[j][c] {
                    self.rec.outs.push((a.id, t, c == 1, out));
                }
                self.rec.out[j][c] = out;
            }
        }
    }

    /// A new pane's account: where today's rule places a pane from
    /// nowhere, on the accounts as last read (as the script starts them
    /// before the first reading); with no account taking it, the one with
    /// the most week left.
    pub(super) fn place(&mut self, k: usize, t: i64) {
        let st = &mut self.st;
        let mut feed = self.drv.seen.feed.clone();
        if feed.quants.is_empty() {
            feed.quants = st.windowed.iter().map(|a| a.read(t, [0.0; 2])).collect();
            feed.exact = st.windowed.iter().map(|a| a.read_exact(t, [0.0; 2])).collect();
            feed.at = t;
        }
        let scene = obs::scene(st, &feed, t, false, self.drv.seen.slope_f());
        let p = &st.panes[k];
        let class = if p.fable_main { Class::Restricted } else { Class::Plain };
        let (f, n, _) = default_rate(class);
        let mover = Mover { class: today::class_of(class, f), rate: f + n, tokens: Some(p.ctx), fable: Some(f) };
        let day = st.day_moves.iter().filter(|at| clock::within(t, **at, clock::DAY_S)).count();
        let best = || st.windowed.iter().filter(|a| !a.lost).max_by(|a, b| a.w.total_cmp(&b.w).then(b.id.cmp(&a.id))).map(|a| a.id);
        if let Some(to) = scene.place_new(mover, day).or_else(best) {
            st.panes[k].on = to;
        }
    }
}
