//! The event loop.  Each fleet event first runs the fleet up to its
//! moment, then takes effect, then the policy has a pass; a pass only
//! the policy asked for (`due`, or the dense driver's two-second tick)
//! runs nothing and touches the fleet only when it decides something.
//! At most one pass a second: the policy reads the same thing twice in
//! one second.

use super::fleet::{self, asked};
use super::policy::{self, Act, Driver};
use super::price::Price;
use super::r#gen::rng::Stream;
use super::state::{Ev, State};
use super::{Config, Outcome};

mod accounts;
mod record;
pub use record::{Before, History, Record, Sample};
use crate::quota::Class;
use crate::quota::replay::Why;
use crate::quota::speed::default_rate;
use crate::sched::drive::clock;

/// The dense driver's tick, and the grid a sparse wake is rounded up to.
pub const TICK_S: i64 = 2;

struct Run<'a> {
    cfg: &'a Config<'a>,
    st: State,
    price: Price,
    drv: Driver,
    read: Stream,
    feed: Stream,
    feed_out_until: i64,
    last_pass: Option<i64>,
    wake: Option<i64>,
    events: u64,
    /// The accounts the world loses, by id.
    lost: Vec<u8>,
    /// Each pane's rewrite at the pass, reused.
    rw: Vec<f64>,
    rec: Record,
}

pub fn run(cfg: &Config) -> Outcome {
    let s = cfg.script;
    let shares = cfg.shares;
    let mut r = Run {
        cfg,
        st: State::new(s),
        price: Price::new(cfg.params, shares, s.windowed.len(), s.end),
        drv: Driver::new(cfg.policy, cfg.limits, s, cfg.dense),
        read: Stream::new(cfg.world, cfg.seed, "read"),
        feed: Stream::new(cfg.world, cfg.seed, "feed"),
        feed_out_until: i64::MIN,
        last_pass: None,
        wake: None,
        events: 0,
        lost: Vec::new(),
        rw: Vec::new(),
        rec: Record::default(),
    };
    r.drv.probe(cfg.probe);
    r.drv.ask(cfg.ask);
    cfg.five.inspect(|w| super::five::init(&mut r.st, w, cfg.world, cfg.seed));
    if !cfg.fives.is_empty() {
        super::five::start(&mut r.st, cfg.fives);
    }
    r.seed_events();
    while let Some((t, ev)) = r.st.q.pop() {
        if t >= s.end {
            break;
        }
        r.event(t, ev);
    }
    fleet::advance(&mut r.st, s, s.end, &mut r.price);
    r.price.finish();
    Outcome { record: r.rec, short: r.price.short_bins().to_vec(), charges: r.price.charges_from(cfg.warmup), ..super::outcome(cfg, std::mem::take(&mut r.price.weeks), &r.drv, r.events) }
}

impl Run<'_> {
    fn seed_events(&mut self) {
        let s = self.cfg.script;
        let q = &mut self.st.q;
        for (k, p) in s.panes.iter().enumerate() {
            q.push(p.born, Ev::Born(k));
            if let Some(t) = p.turns.first() {
                q.push(t.at, Ev::Turn(k, 0));
            }
            q.push(p.end, Ev::End(k));
        }
        for (j, a) in self.st.windowed.iter().enumerate() {
            q.push(a.renew, Ev::Renew(j));
        }
        for (j, a) in self.st.credited.iter().enumerate() {
            q.push(a.renew, Ev::RenewCredited(j));
            for lot in &a.lots {
                q.push(lot.1, Ev::Lot(j));
            }
        }
        for (i, x) in s.resets.iter().enumerate() {
            q.push(x.at, Ev::Reset(i));
        }
        q.push(0, Ev::Read);
        if self.cfg.dense {
            q.push(0, Ev::Tick);
        }
        self.seed_record();
        self.seed_roster();
    }

    fn event(&mut self, t: i64, ev: Ev) {
        let s = self.cfg.script;
        if let Ev::Probe(_) = ev {
            return self.probe(t);
        }
        if matches!(ev, Ev::Wake | Ev::Tick | Ev::Look) {
            if ev == Ev::Tick {
                self.st.q.push(t + TICK_S, Ev::Tick);
            } else if ev == Ev::Wake && self.wake != Some(t) {
                return;
            }
            if self.last_pass != Some(t) {
                self.drv.catch_up(t);
                self.pass(t, false);
            }
            return;
        }
        if let Ev::Out(j, g) = ev
            && self.st.out_gen[j] != g
        {
            return;
        }
        self.events += 1;
        self.drv.catch_up(t);
        fleet::advance(&mut self.st, s, t, &mut self.price);
        self.apply(t, ev);
        self.after(t);
        self.pass(t, true);
    }

    /// The fleet after an event or an action: window-outs, refusals, run-outs.
    fn after(&mut self, t: i64) {
        let s = self.cfg.script;
        for (j, a) in self.st.windowed.iter().enumerate() {
            if a.phi() <= 1e-12 {
                self.price.window_out(j, t);
            }
        }
        fleet::refusals(&mut self.st, s, self.cfg.tau_ref_s, &mut self.price);
        fleet::schedule_out(&mut self.st, s);
        self.note_outs(t);
    }

    fn apply(&mut self, t: i64, ev: Ev) {
        let s = self.cfg.script;
        let st = &mut self.st;
        match ev {
            Ev::Born(k) => self.born(k, t),
            Ev::State(k, i) => self.state(k, i),
            Ev::End(k) => {
                let p = &mut st.panes[k];
                (p.alive, p.turn, p.resting) = (false, None, false);
                st.end(k);
            }
            Ev::Turn(k, i) => self.start_turn(k, i, t),
            Ev::TurnEnd(k) => {
                let Some(cur) = st.panes[k].turn else { return };
                st.panes[k].turn = None;
                // a pane the record has rest rows for rests only as they say
                let rests = !s.states.contains_key(&s.panes[k].sid);
                match s.panes[k].turns.get(cur + 1) {
                    Some(n) if n.at == t && !n.rest => self.start_turn(k, cur + 1, t),
                    Some(n) => {
                        if rests {
                            st.panes[k].set_resting(true, t);
                        }
                        st.q.push(n.at, Ev::Turn(k, cur + 1));
                    }
                    None if rests => st.panes[k].set_resting(true, t),
                    None => {}
                }
            }
            Ev::Renew(_) | Ev::RenewCredited(_) | Ev::Lot(_) | Ev::Reset(_) | Ev::Read | Ev::Feed(_) | Ev::Lose | Ev::Roster(_) => self.accounts(t, ev),
            Ev::Notice(k, g) => {
                if st.panes[k].notice.is_some_and(|n| n.2 == g) {
                    let to = self.drv.noticed(&self.st, k);
                    self.st.panes[k].notice = None;
                    if let Some((to, exempt)) = to {
                        self.do_move(k, to, Why::Plan, exempt, t);
                    }
                }
            }
            Ev::Moved(i) => self.moved(i, t),
            Ev::Set(i) => self.set(i),
            Ev::Rebind(i) => self.rebind(i, t),
            Ev::Out(..) | Ev::Stall(_) | Ev::Wake | Ev::Tick | Ev::Probe(_) | Ev::Look => {}
        }
    }

    fn born(&mut self, k: usize, t: i64) {
        if self.cfg.script.panes[k].on == 0 {
            self.place(k, t);
        }
        let rests = self.rests_at(k, t);
        let st = &mut self.st;
        let p = &mut st.panes[k];
        p.alive = true;
        p.set_resting(rests, t);
        p.bound_at = Some(t);
        p.used.watched(t);
        // a reading measures only live panes: one born after the
        // first reading starts at what that reading would say of it
        if st.read_once {
            let class = if p.fable_main { Class::Restricted } else { Class::Plain };
            let (f, n, known) = default_rate(class);
            p.speed = (f * self.cfg.bias, n * self.cfg.bias, known);
        }
        self.drv.seen.seen(t, p.sid);
        st.born(k);
        self.history(k, t);
    }

    fn start_turn(&mut self, k: usize, i: usize, t: i64) {
        let s = self.cfg.script;
        let p = &mut self.st.panes[k];
        let turn = s.panes[k].turns[i];
        let rests = s.states.contains_key(&p.sid) && p.resting;
        (p.turn, p.attended) = (Some(i), turn.attended);
        p.set_resting(rests, t);
        self.st.q.push(turn.until.max(t + 1), Ev::TurnEnd(k));
    }

    fn pass(&mut self, t: i64, advanced: bool) {
        self.last_pass = Some(t);
        // only a live pane's rewrite is ever asked for
        self.rw.resize(self.st.panes.len(), 0.0);
        for &k in &self.st.live {
            self.rw[k] = self.price.rewrite(&self.st.panes[k], t);
        }
        let rw = &self.rw;
        let acts = self.drv.pass(&mut self.st, t, |k| rw[k]);
        if !acts.is_empty() {
            if !advanced {
                self.events += 1;
                fleet::advance(&mut self.st, self.cfg.script, t, &mut self.price);
            }
            let moved = acts.iter().any(|a| matches!(a, Act::Move(..)));
            for a in acts {
                match a {
                    Act::Move(k, to, why) => self.do_move(k, to, why, false, t),
                    Act::Notice(k, to) => {
                        self.drv.log.push((t, "sim.notice", format!("sid={} to={to}", self.st.panes[k].sid)));
                        policy::notice(&mut self.st, k, to, t);
                    }
                }
            }
            if moved {
                self.drv.moved(&self.st, t);
            }
            self.after(t);
        }
        if self.cfg.dense {
            return;
        }
        let at = self.drv.due(&self.st, t).map(|d| (d.max(t + 1) + TICK_S - 1).div_euclid(TICK_S) * TICK_S);
        if at != self.wake {
            self.wake = at;
            if let Some(at) = at {
                self.st.q.push(at, Ev::Wake);
            }
        }
    }

    /// Pane `k` moves to `to` for `why`; `exempt`, a planned switch that
    /// averts a refusal, is left out of the fleet's day as the shell
    /// leaves out its `clock::EXEMPT_ORDER` moves.
    fn do_move(&mut self, k: usize, to: u8, why: Why, exempt: bool, t: i64) {
        let s = self.cfg.script;
        let p = &self.st.panes[k];
        if !p.alive || p.on == to {
            return;
        }
        let rate = asked(&self.st, s, k);
        if why != Why::Out {
            let cut = p.turn.map_or(0.0, |i| (rate[0] + rate[1]) * (t - s.panes[k].turns[i].at) as f64 / 3600.0);
            self.price.switch(t, p, rate, cut);
        }
        let p = &mut self.st.panes[k];
        p.left = Some((p.on, t));
        p.on = to;
        p.bound_at = Some(t);
        p.notice = None;
        let word = if exempt { clock::EXEMPT_ORDER } else { why.word() };
        if clock::counts_today(word) {
            self.st.day_moves.retain(|at| clock::within(t, *at, clock::DAY_S));
            self.st.day_moves.push(t);
        }
        let p = &mut self.st.panes[k];
        if why != Why::Out {
            p.rebalanced_at = Some(t);
        }
        match why {
            Why::Plan => p.planned.push(t),
            Why::Out => {}
            _ => p.rest_moves.push(t),
        }
        if why.lapse() {
            let j = self.st.windowed_ix(to);
            let renews = j.and_then(|j| self.st.renewals[j].iter().copied().filter(|r| *r > t).min());
            self.st.panes[k].lapse_until = renews;
        }
        let p = &self.st.panes[k];
        self.drv.log.push((t, "sim.switch", format!("sid={} to={to} why={word}", p.sid)));
    }
}
