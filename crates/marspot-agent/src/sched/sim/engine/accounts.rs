//! The accounts' events: renewals, credit lots, resets, readings.

use super::Run;
use crate::quota::Class;
use crate::sched::sim::acct::{KAPPA, Windowed};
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
            // what lapsed, the panes on the account and the Fable panes out anywhere
            let id = st.windowed[j].id;
            let count = |f: &dyn Fn(&crate::sched::sim::state::Pane) -> bool| st.panes.iter().filter(|p| p.alive && f(p)).count();
            let (fable_on, plain_on) = (count(&|p| p.on == id && p.fable_main), count(&|p| p.on == id && !p.fable_main));
            let out = count(&|p| p.blocked && p.fable_main);
            let line = format!("acct=P{id} left_w={:.5} left_f={:.5} stranded={:.5} fable_on={fable_on} plain_on={plain_on} fable_blocked={out}", left.w, left.v, left.stranded);
            self.drv.log.push((t, "sim.renew", line));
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
        Ev::Feed(i) => self.feed(t, self.cfg.feeds[i].1),
        Ev::Lose => {
            for j in 0..st.windowed.len() {
                if self.lost.contains(&st.windowed[j].id) {
                    st.windowed[j].lose();
                    st.out_at[j] = None;
                }
            }
        }
        Ev::Roster(i) => {
            let (_, id, comes) = self.cfg.roster[i];
            if let Some(j) = st.windowed_ix(id) {
                if comes { st.windowed[j].join() } else { st.windowed[j].lose() }
                st.out_at[j] = None;
            }
        }
            _ => {}
        }
    }

    /// The world's losses and the run's roster: an account whose first
    /// roster line brings it is not there until then.
    pub(super) fn seed_roster(&mut self) {
        if let Some(loss) = self.cfg.loss {
            let ids: Vec<String> = self.st.windowed.iter().map(|a| format!("P{}", a.id)).collect();
            let (at, lost) = loss.draw(self.cfg.world, self.cfg.seed, 0, &ids);
            self.lost = lost.iter().filter_map(|x| x.strip_prefix('P')?.parse().ok()).collect();
            self.st.q.push(at, Ev::Lose);
        }
        for (i, &(at, id, comes)) in self.cfg.roster.iter().enumerate() {
            let first = self.cfg.roster.iter().filter(|r| r.1 == id).min_by_key(|r| r.0).is_some_and(|r| r.0 == at);
            if let Some(j) = self.st.windowed_ix(id).filter(|_| comes && first) {
                self.st.windowed[j].lose();
            }
            self.st.q.push(at, Ev::Roster(i));
        }
    }

    fn reset(&mut self, i: usize, t: i64) {
        let mut x = self.cfg.script.resets[i];
        if x.acct == 0 {
            let Some(a) = claimed(&self.st.windowed, x.kind, t) else { return };
            x.acct = a.id;
        }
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
    /// out or comes at the record's moments (`Ev::Feed`); the panes'
    /// speeds are measured either way.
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
                    if self.cfg.shadow.is_none_or(|sh| sh.uses.is_empty()) {
                        p.used.add(t, class, p.unwritten[c]);
                    }
                    self.drv.seen.used(t, p.sid, class, p.unwritten[c]);
                }
            }
            p.unwritten = [0.0; 2];
            if let Some(sh) = self.cfg.shadow.filter(|sh| !sh.uses.is_empty()) {
                // beside the record a pane's speed is what the shell's own lines wrote
                sh.feed(p, t);
            }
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
        if self.cfg.feeds.is_empty() {
            let err = self.errs();
            if t < self.feed_out_until {
                return;
            }
            self.set_feed(t, &err);
            if self.feed.uniform() < OUT_PER_H * self.cfg.read_s as f64 / 3600.0 {
                self.feed_out_until = t + (OUT_S[0] + (OUT_S[1] - OUT_S[0]) * self.feed.uniform()) as i64;
            }
        }
        credited_spent(&mut self.st);
    }

    /// Each account's reading error, drawn.
    fn errs(&mut self) -> Vec<[f64; 2]> {
        self.st.windowed.iter().map(|_| [0, 1].map(|_| READ_ERR * (2.0 * self.read.uniform() - 1.0))).collect()
    }

    /// The feed brings the accounts as they are now, measured at `at`.
    fn set_feed(&mut self, at: i64, err: &[[f64; 2]]) {
        let feed = &mut self.drv.seen.feed;
        feed.quants = self.st.windowed.iter().zip(err).map(|(a, e)| a.read(at, *e)).collect();
        feed.exact = self.st.windowed.iter().zip(err).map(|(a, e)| a.read_exact(at, *e)).collect();
        feed.fives = crate::sched::sim::five::read(&self.st, &mut feed.quants, &mut feed.exact);
        if !self.cfg.fives.is_empty() {
            crate::sched::sim::five::show(&self.st, at, &mut feed.quants);
        }
        self.drv.seen.feed.at = at;
        self.drv.seen.note_trends();
    }

    /// The feed brings the accounts as the record has it, measured at `at`:
    /// beside the record, the readings themselves.
    fn feed(&mut self, t: i64, at: i64) {
        let err = self.errs();
        match self.cfg.shadow {
            Some(sh) => {
                // a shell started anew measures the readings' slopes afresh
                if sh.restarted(self.drv.seen.feed.at, t) {
                    self.drv.seen.slopes.clear();
                }
                self.drv.seen.feed.quants = sh.quants(t, at, self.st.windowed.iter().map(|a| a.id));
                self.drv.seen.feed.exact = self.drv.seen.feed.quants.clone();
                self.drv.seen.feed.at = at;
                self.drv.seen.feed.kappa = Some(sh.kappa(t));
                self.drv.seen.note_trends();
            }
            None => self.set_feed(at, &err),
        }
    }
}

/// The account a grant is claimed on: where what it gives back has the
/// longest to be used, the room given back times the time to the renewal
/// that would give it back anyway.
fn claimed(accounts: &[Windowed], kind: ResetKind, t: i64) -> Option<&Windowed> {
    let worth = |a: &Windowed| {
        let back = if kind == ResetKind::Window { KAPPA - a.v } else { 1.0 - a.w };
        back.max(0.0) * (a.renew - t).clamp(0, WEEK_S) as f64
    };
    accounts.iter().filter(|a| !a.lost).max_by(|a, b| worth(a).total_cmp(&worth(b)).then(b.id.cmp(&a.id)))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sched_sim_a_reset_is_claimed_where_its_room_has_time_to_be_used() {
        let a = |id: u8, w: f64, v: f64, renew_h: i64| Windowed { id, w, v, renew: renew_h * 3600, lost: false };
        let on = |accounts: &[Windowed], kind: ResetKind| claimed(accounts, kind, 0).map(|a| a.id);
        // spent on the eve of its renewal: the one half spent with days to go
        assert_eq!(on(&[a(1, 0.0, 0.0, 2), a(2, 0.5, 0.25, 96)], ResetKind::Full), Some(2));
        // the same time left: the one with less left, then the lower number
        assert_eq!(on(&[a(1, 0.5, 0.0, 96), a(2, 0.1, 0.0, 96), a(3, 0.1, 0.0, 96)], ResetKind::Full), Some(2));
        assert_eq!(on(&[a(1, 0.0, KAPPA, 96), a(2, 0.9, 0.1, 96)], ResetKind::Window), Some(2));
        assert_eq!(on(&[Windowed { lost: true, ..a(1, 0.0, 0.0, 96) }], ResetKind::Full), None);
    }
}
