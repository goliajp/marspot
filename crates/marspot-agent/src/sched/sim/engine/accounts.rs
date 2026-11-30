//! The accounts' events: renewals, credit lots, resets, readings.

use super::Run;
use crate::quota::Class;
use crate::sched::sim::script::{Quota, ResetKind, WEEK_S};
use crate::sched::sim::state::Ev;

/// Feed outages: how often one starts an hour, how long one lasts.
const OUT_PER_H: f64 = 0.01;
const OUT_S: [f64; 2] = [20.0 * 60.0, 180.0 * 60.0];
/// One point of reading error either way at most.
const READ_ERR: f64 = 0.01;

impl Run<'_> {
    pub(super) fn accounts(&mut self, t: i64, ev: Ev) {
        let st = &mut self.st;
        match ev {
        Ev::Renew(j) => {
            let left = st.windowed[j].renew();
            st.out_at[j] = None;
            self.price.renew(j, t, left);
            let next = st.renewals[j].pop().unwrap_or(t + WEEK_S);
            st.windowed[j].renew = next;
            st.q.push(next, Ev::Renew(j));
        }
        Ev::RenewCredited(j) => {
            st.credited[j].renew(WEEK_S);
            st.q.push(st.credited[j].renew, Ev::RenewCredited(j));
        }
        Ev::Lot(j) => {
            let lost = st.credited[j].expire(t);
            self.price.credits_lapsed(t, lost);
        }
        Ev::Reset(i) => self.reset(i, t),
        Ev::Read => self.read_accounts(t),
        Ev::Lose => {
            for j in 0..st.windowed.len() {
                if self.lost.contains(&st.windowed[j].id) {
                    st.windowed[j].lose();
                    st.out_at[j] = None;
                }
            }
        }
            _ => {}
        }
    }

    fn reset(&mut self, i: usize, t: i64) {
        let x = self.cfg.script.resets[i];
        self.st.out_at.iter_mut().for_each(|o| *o = None);
        match x.kind {
            ResetKind::Full => self.st.windowed_ix(x.acct).into_iter().for_each(|j| self.st.windowed[j].reset_full()),
            ResetKind::Window => {
                let theta = self.cfg.theta;
                self.st.windowed_ix(x.acct).into_iter().for_each(|j| self.st.windowed[j].reset_fable(theta));
            }
            ResetKind::CreditFull => {
                if let Some(j) = self.st.credited.iter().position(|a| a.id == x.acct) {
                    self.st.credited[j].reset_full(t, WEEK_S);
                    self.st.q.push(self.st.credited[j].renew, Ev::RenewCredited(j));
                }
            }
        }
    }

    /// The accounts read with this reading's error, unless the feed is
    /// out; the panes' speeds are measured either way.
    fn read_accounts(&mut self, t: i64) {
        let st = &mut self.st;
        st.q.push(t + self.cfg.read_s, Ev::Read);
        st.read_once = true;
        let mut seen = std::mem::take(&mut st.ended);
        seen.extend_from_slice(&st.live);
        marspot_sort::all(&mut seen);
        for &k in &seen {
            let p = &mut st.panes[k];
            for (c, class) in [Class::Restricted, Class::Plain].into_iter().enumerate() {
                if p.unwritten[c] > 0.0 {
                    p.used.add(t, class, p.unwritten[c]);
                    self.drv.seen.used(t, p.sid, class, p.unwritten[c]);
                }
            }
            p.unwritten = [0.0; 2];
            p.used.prune(t);
            let class = if p.fable_main { Class::Restricted } else { Class::Plain };
            let (f, n, known) = p.used.rate_or_default(t, class);
            p.speed = (f * self.cfg.bias, n * self.cfg.bias, known);
        }
        if t.rem_euclid(3600) == 0 {
            let live: Vec<u64> = st.live.iter().map(|k| &st.panes[*k]).filter(|p| p.quota == Quota::Window).map(|p| p.sid).collect();
            let t0 = std::time::Instant::now();
            self.drv.seen.hour(t, &self.cfg.script.hours, &live);
            self.drv.split[0] += t0.elapsed().as_secs_f64();
        }
        let err: Vec<[f64; 2]> = st.windowed.iter().map(|_| [0, 1].map(|_| READ_ERR * (2.0 * self.read.uniform() - 1.0))).collect();
        if t < self.feed_out_until {
            return;
        }
        self.drv.seen.feed.quants = st.windowed.iter().zip(&err).map(|(a, e)| a.read(t, *e)).collect();
        self.drv.seen.feed.at = t;
        self.drv.seen.note_trends();
        if self.feed.uniform() < OUT_PER_H * self.cfg.read_s as f64 / 3600.0 {
            self.feed_out_until = t + (OUT_S[0] + (OUT_S[1] - OUT_S[0]) * self.feed.uniform()) as i64;
        }
        credited_spent(st);
    }
}

/// A credited pane whose week is spent goes to the other account while
/// that one has week; it stays and pays otherwise, under every policy.
fn credited_spent(st: &mut crate::sched::sim::state::State) {
    for i in 0..st.live.len() {
        let k = st.live[i];
        let p = &st.panes[k];
        let Some(j) = st.credited.iter().position(|a| a.id == p.on) else { continue };
        if p.quota != Quota::Credits || st.credited[j].w > 0.0 {
            continue;
        }
        if let Some(o) = st.credited.iter().find(|a| a.w > 0.0) {
            st.panes[k].on = o.id;
        }
    }
}
