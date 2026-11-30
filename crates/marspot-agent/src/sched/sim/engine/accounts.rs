//! The accounts' events: renewals, Codex lots, resets, readings.

use super::Run;
use crate::quota::Class;
use crate::sched::sim::script::{Agent, ResetKind, WEEK_S};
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
            let left = st.claude[j].renew();
            st.out_at[j] = None;
            self.price.renew(j, t, left);
            let next = st.renewals[j].pop().unwrap_or(t + WEEK_S);
            st.claude[j].renew = next;
            st.q.push(next, Ev::Renew(j));
        }
        Ev::RenewCodex(j) => {
            st.codex[j].renew(WEEK_S);
            st.q.push(st.codex[j].renew, Ev::RenewCodex(j));
        }
        Ev::Lot(j) => {
            let lost = st.codex[j].expire(t);
            self.price.credits_lapsed(t, lost);
        }
        Ev::Reset(i) => self.reset(i, t),
        Ev::Read => self.read_accounts(t),
            _ => {}
        }
    }

    fn reset(&mut self, i: usize, t: i64) {
        let x = self.cfg.script.resets[i];
        self.st.out_at.iter_mut().for_each(|o| *o = None);
        match x.kind {
            ResetKind::ClaudeFull => self.st.claude_ix(x.acct).into_iter().for_each(|j| self.st.claude[j].reset_full()),
            ResetKind::ClaudeFable => {
                let theta = self.cfg.theta;
                self.st.claude_ix(x.acct).into_iter().for_each(|j| self.st.claude[j].reset_fable(theta));
            }
            ResetKind::CodexFull => {
                if let Some(j) = self.st.codex.iter().position(|a| a.id == x.acct) {
                    self.st.codex[j].reset_full(t, WEEK_S);
                    self.st.q.push(self.st.codex[j].renew, Ev::RenewCodex(j));
                }
            }
        }
    }

    /// The accounts read with this reading's error, unless the feed is
    /// out; the panes' speeds are measured either way.
    fn read_accounts(&mut self, t: i64) {
        let st = &mut self.st;
        st.q.push(t + self.cfg.read_s, Ev::Read);
        for p in st.panes.iter_mut() {
            let class = if p.fable_main { Class::Restricted } else { Class::Plain };
            p.speed = p.used.rate_or_default(t, class);
        }
        let err: Vec<[f64; 2]> = st.claude.iter().map(|_| [0, 1].map(|_| READ_ERR * (2.0 * self.read.unit() - 1.0))).collect();
        if t < self.feed_out_until {
            return;
        }
        self.drv.feed.quants = st.claude.iter().zip(&err).map(|(a, e)| a.read(t, *e)).collect();
        self.drv.feed.at = t;
        if self.feed.unit() < OUT_PER_H * self.cfg.read_s as f64 / 3600.0 {
            self.feed_out_until = t + (OUT_S[0] + (OUT_S[1] - OUT_S[0]) * self.feed.unit()) as i64;
        }
        // a Codex pane whose week is spent goes to the other account while
        // that one has week; it stays and pays otherwise, under every policy
        for k in 0..st.panes.len() {
            let p = &st.panes[k];
            let Some(j) = st.codex.iter().position(|a| a.id == p.on) else { continue };
            if p.agent != Agent::Codex || st.codex[j].w > 0.0 {
                continue;
            }
            if let Some(o) = st.codex.iter().find(|a| a.w > 0.0) {
                st.panes[k].on = o.id;
            }
        }
    }
}
