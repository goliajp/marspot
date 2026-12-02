//! The week past v5's pane horizon: room that lapses at a renewal
//! further out than a day, and Fable room other work strands.
//!
//! v5's `J` follows the panes for a day (`v5_run::H`); most accounts
//! renew later, and what happens to their room by then decides two
//! losses `J` cannot see.  On an account other work first takes the room
//! only it can use (`Quant::n`, the week beyond what the Fable window
//! can use); each point past that is Fable-usable room gone, and when
//! the week is full the window's rest lapses at its renewal, even while
//! Fable panes run short elsewhere.  And week room no pane on the
//! account will reach by its renewal lapses unused.
//!
//! Every pane is held where it is at its 24-hour mean until its account
//! renews (at most `WEEK_H`).  A lost point costs what the room is
//! worth to the fleet over that time: the weight of v5's scenarios (its
//! low, level and high day bands) in which the fleet's demand held so
//! long asks more than the fleet's room, the Fable work of the Fable
//! room for a stranded point, all work of all room for a lapsed one.
//! Where the fleet has room to spare in every scenario, room lapses
//! whatever the layout and a lost point costs nothing.  The lapse of an
//! account renewing inside the day is `J`'s already and not counted
//! again.

use super::super::{Input, Pane};
use super::super::objective::{LOW, Q};
use super::{Bands, Spread};

/// The longest any account's room is held, hours.
pub const WEEK_H: f64 = 168.0;

/// The Fable work and other work pane `p` draws an hour, weeks: a
/// Fable pane draws both, any other pane draws all its use from the week.
fn draw(p: &Pane) -> [f64; 2] {
    let x = p.mean;
    if p.restricted { [x[0], x[1]] } else { [0.0, x[0] + x[1]] }
}

/// The week's losses of a layout, weeks, and their prices.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Week {
    pub stranded: f64,
    pub lapsed: f64,
    pub price_f: f64,
    pub price_w: f64,
}

impl Week {
    pub fn cost(&self) -> f64 {
        self.price_f * self.stranded + self.price_w * self.lapsed
    }
}

/// The week's losses with pane `k` of `input` on `on[k]`; `on` names
/// an account for every pane.
pub fn week(input: &Input, sp: &Spread, on: &[u8]) -> Week {
    let mut w = Week::default();
    let (mut fable_room, mut room, mut need) = (0.0, 0.0, [0.0; 2]);
    for a in input.accounts {
        let q = &a.q;
        let hold = q.t.clamp(0.0, WEEK_H);
        let mut drawn = [0.0; 2];
        for (k, p) in input.panes.iter().enumerate() {
            if on[k] == q.id {
                let d = draw(p);
                drawn = [drawn[0] + d[0] * hold, drawn[1] + d[1] * hold];
            }
        }
        need = [need[0] + drawn[0], need[1] + drawn[1]];
        if !q.open {
            continue;
        }
        let r = q.r.max(0.0);
        fable_room += q.phi();
        room += r;
        w.stranded += (drawn[1].min(r) - q.n()).clamp(0.0, q.phi());
        if q.t > super::super::v5_run::H {
            w.lapsed += (r - drawn[0].min(q.phi()) - drawn[1]).max(0.0);
        }
    }
    for (band, q) in [LOW, 0, 1].into_iter().zip(Q) {
        let m = sp.at(Bands { fable: band, plain: band });
        let (f, all) = (need[0] * m[0], need[0] * m[0] + need[1] * m[1]);
        w.price_f += if f > fable_room { q } else { 0.0 };
        w.price_w += if all > room { q } else { 0.0 };
    }
    w
}

#[cfg(test)]
#[path = "v5_strand_tests.rs"]
mod tests;
