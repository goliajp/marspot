//! Refusals inside a run: who is refused at a moment and where each
//! refused pane goes.

use super::super::objective::speeds_at;
use super::super::{FableGuard, STALL_REFUSAL_H};
use super::{Ctx, Sim, Totals};
use crate::quota::{EPS, FEED_STEP};
use crate::quota::choose::MUST_LAST_H;

/// Under protection a refusal of an attended pane, which stalls the
/// person at it mid-turn, is charged this much more, weeks (two points,
/// what the profiles' design priced every refusal at).
const ATTENDED_REFUSAL: f64 = 0.02;

impl Sim {
    /// Marks the accounts that stopped serving at `at`, and gives the
    /// panes they refuse.  A pane is refused only on an account that
    /// fails its class, and a pane placed lands where its class is
    /// served: who is refused is known before the first is placed, and
    /// they go in input order.
    fn due_at(&mut self, c: &Ctx, at: f64) -> Vec<usize> {
        let mut due = std::mem::take(&mut self.due);
        due.clear();
        for j in 0..self.r.len() {
            let (plain, window) = (self.serves(c, j, false), self.phi(j) > EPS);
            if self.empty[j].is_none() && (!plain || (self.load[j][0] > 0.0 && !window)) {
                self.empty[j] = Some(at);
            }
            if !plain {
                due.extend_from_slice(&self.at.panes[j]);
            } else if self.at.restricted[j] > 0 && !window {
                due.extend(self.at.panes[j].iter().copied().filter(|&k| c.input.panes[k].restricted));
            }
        }
        marspot_sort::all(&mut due);
        due
    }

    /// Every pane its account cannot serve at `at` is refused and placed.
    pub(super) fn refuse(&mut self, c: &Ctx, at: f64, band: usize, t: &mut Totals) {
        let due = self.due_at(c, at);
        // who can take a pane does not change while panes are placed
        let mut open = std::mem::take(&mut self.open_to);
        if !due.is_empty() {
            for (cl, v) in open.iter_mut().enumerate() {
                v.clear();
                v.extend((0..self.r.len()).filter(|&j| c.fresh[j] && self.serves(c, j, cl == 0)));
            }
        }
        let mut moved: Option<(usize, Option<usize>)> = None;
        for &k in &due {
            let p = &c.input.panes[k];
            let Some(j) = self.at.on[k] else { continue };
            t.refusals += 1;
            // refused for the restricted window on the account its schedule
            // moved it to, the week still holding; under protection the
            // window runs out on unattended panes by design
            if std::mem::take(&mut self.moved[k]) && c.input.limits.fable == FableGuard::Price && self.serves(c, j, false) {
                t.target_refusals += 1;
            }
            let attended = p.attended && c.input.limits.fable != FableGuard::Price;
            t.refused += p.rewrite + c.input.limits.refusal_extra + if attended { ATTENDED_REFUSAL } else { 0.0 };
            t.eff += STALL_REFUSAL_H;
            let sp = speeds_at(p, band);
            self.j.refused_rw += p.rewrite;
            self.j.refused_speed += sp[0] + sp[1];
            self.j.refused_att += u16::from(p.attended);
            self.j.refused_n += 1;
            if p.attended {
                self.j.refused_att_speed += sp[0] + sp[1];
            }
            if self.refused.len() < 256 {
                self.refused.push((k, at));
            }
            // the loads as a full sum would give them before this pane is
            // placed: only the two accounts the last pane moved between
            // change, and one that serves nobody is read by no fallback
            // before the next step sums every account
            match moved {
                None => self.loads(c),
                Some((a, b)) => {
                    if self.serves(c, a, false) {
                        self.load_of(c, a);
                    }
                    if let Some(b) = b {
                        self.load_of(c, b);
                    }
                }
            }
            let to = self.fallback(c, k, j, at, band, &open[usize::from(!p.restricted)]);
            self.place(c, k, to);
            moved = Some((j, to));
        }
        self.due = due;
        self.open_to = open;
    }

    pub(super) fn load_of(&mut self, c: &Ctx, j: usize) {
        self.known[j] = self.key(j);
        let (sep, tot) = self.at.sums(c.input, j);
        self.load[j] = if self.phi(j) > EPS { sep } else { [0.0, tot] };
        for cl in 0..2 {
            if c.young_on[cl] == Some(j) && self.serves(c, j, cl == 0) {
                self.load[j][cl] += c.input.young[cl];
            }
        }
    }

    /// Where pane `k` refused on `from` at `at` goes, among `open` that
    /// take its class, as the live rule places a pane that has to move:
    /// not to an account at its last percent while another takes it;
    /// then first where it lasts `MUST_LAST_H` with the pane added, or
    /// the account renews for its class before it empties (a restricted
    /// pane's window, or the week); then the longest lasting.
    /// Under protection an unattended pane does not go where an attended
    /// one is: it waits instead, and the quota stays for the person.
    fn fallback(&self, c: &Ctx, k: usize, from: usize, at: f64, band: usize, open: &[usize]) -> Option<usize> {
        let p = &c.input.panes[k];
        let keep = !p.attended && c.input.limits.fable != FableGuard::Price;
        let held = |j: usize| keep && self.at.panes[j].iter().any(|&o| c.input.panes[o].attended);
        let s = speeds_at(p, band);
        let lasts = |j: usize| {
            let [a, b] = self.load[j];
            let mut h = self.r[j] / (a + b + s[0] + s[1]).max(1e-12);
            if p.restricted {
                h = h.min(self.phi(j) / (a + s[0]).max(1e-12));
            }
            h
        };
        let last = |j: usize| self.r[j] <= FEED_STEP + EPS || (p.restricted && self.f[j] <= c.input.window_full * FEED_STEP + EPS);
        // a restricted pane is served again when its window renews, as
        // the live rule reads it: the nearer of the window and the week
        let short = |j: usize, h: f64| {
            let q = &c.input.accounts[j].q;
            let renews = if p.restricted && !self.renewed_f[j] { q.tf.min(q.t) } else { q.t } - at;
            h < MUST_LAST_H && (self.renewed[j] || renews <= 0.0 || renews > h)
        };
        // the lowest rank, the longest lasting among equals, the lowest
        // index among those
        let mut best: Option<(usize, (bool, bool), f64)> = None;
        for &j in open.iter().filter(|&&j| j != from && !held(j)) {
            let h = lasts(j);
            let rank = (last(j), short(j, h));
            if best.is_none_or(|b| rank < b.1 || (rank == b.1 && h.total_cmp(&b.2).is_gt())) {
                best = Some((j, rank, h));
            }
        }
        best.map(|b| b.0)
    }
}
