//! The class plan as log lines, amounts in points.  Each line fits 16
//! accounts with two-digit ids under the logger's 480-byte cap.

use std::fmt::Write;

use super::{H2, Level1, Scenarios};

/// `v` to `digits` decimals, never `-0.0`: a value that rounds to zero
/// prints as zero whatever its sign.
fn fixed(v: f64, digits: usize) -> String {
    let half = 0.5 * 10f64.powi(-(digits as i32));
    format!("{:.*}", digits, if v.abs() < half { 0.0 } else { v })
}

fn pts(w: f64) -> String {
    fixed(w * 100.0, 2)
}

/// Points to a tenth, for the per-account and scenario lines.
fn pts1(w: f64) -> String {
    fixed(w * 100.0, 1)
}

/// `id:` and `[every class, plain only]` prices per account, `-` for a
/// closed one.
fn price_list(ids: &[u8], price: &[Option<[f64; 2]>]) -> String {
    let each: Vec<String> = ids
        .iter()
        .zip(price)
        .map(|(id, p)| p.map_or_else(|| format!("{id}:-"), |p| format!("{id}:{}/{}", fixed(p[0], 2), fixed(p[1], 2))))
        .collect();
    each.join(",")
}

impl Level1 {
    /// Demand unserved of `class` before `until_h`.
    pub fn unserved_until(&self, class: usize, until_h: f64) -> f64 {
        self.unserved[class].iter().zip(self.cuts.windows(2)).filter(|(_, c)| c[1] <= until_h + 1e-9).map(|(u, _)| u).sum()
    }

    /// `sched.level1`: served and unserved per class (inside the pane
    /// horizon and the week), `pi`, the fluid bound and its parts, the
    /// claims (at most four).  Per account: `acct_line` and
    /// `price_line`; the scenarios: `Scenarios::line`.
    pub fn line(&self) -> String {
        let mut s = String::new();
        let un = |k: usize, h: f64| pts(self.unserved_until(k, h));
        let m = &self.money;
        let _ = write!(
            s,
            "served={}/{} unserved_h2={}/{} unserved={}/{} pi={} bound={} lapsed={} reserve_taken={} offers_lost={} combos={} tf_early={} claims=",
            pts(self.served[0]),
            pts(self.served[1]),
            un(0, H2),
            un(1, H2),
            un(0, f64::INFINITY),
            un(1, f64::INFINITY),
            fixed(self.pi, 2),
            pts(m.total),
            pts(m.lapsed),
            pts(m.reserve_taken),
            pts(m.offers_lost),
            self.combos,
            self.tf_early,
        );
        let claims: Vec<String> = self.claims.iter().map(|c| format!("P{}#{}@{}h:{}", c.account, c.offer, fixed(c.at_h, 1), pts(c.value))).collect();
        s.push_str(if claims.is_empty() { "-" } else { "" });
        s.push_str(&claims.join(","));
        s
    }

    /// `sched.level1.acct`: per account `id:reserve/spare`.
    pub fn acct_line(&self, ids: &[u8]) -> String {
        let each: Vec<String> = ids.iter().enumerate().map(|(a, id)| format!("{id}:{}/{}", pts1(self.reserve[a]), pts1(self.spare[a]))).collect();
        format!("acct={}", each.join(","))
    }

    /// `sched.level1.price`: per account `id:` the price of one more
    /// point usable by every class and by the plain class only.
    pub fn price_line(&self, ids: &[u8]) -> String {
        format!("price={}", price_list(ids, &self.price))
    }
}

impl Scenarios {
    /// `sched.level1.scen`: per scenario (low, middle, high) the unserved
    /// demand per class, the week and the window lapsing at the renewals
    /// and held at the end; `unserved_min`; per account `id:` the weighted
    /// prices.
    pub fn line(&self, ids: &[u8]) -> String {
        let mut s = String::from("scen=");
        for (k, (name, e)) in ["lo", "mid", "hi"].iter().zip(&self.each).enumerate() {
            let sep = if k == 0 { "" } else { "," };
            let [u, l, h] = [e.unserved, e.renewal_lapse, e.held].map(|p| p.map(pts1));
            let _ = write!(s, "{sep}{name}:u{}/{}:l{}/{}:h{}/{}", u[0], u[1], l[0], l[1], h[0], h[1]);
        }
        let _ = write!(s, " unserved_min={} qprice=", pts1(self.unserved_min));
        s.push_str(&price_list(ids, &self.price));
        s
    }

    /// `sched.level1.nprice`: per account `id:` the weighted price of
    /// drawing a point now, `Phi` and `N`.
    pub fn now_line(&self, ids: &[u8]) -> String {
        format!("nprice={}", price_list(ids, &self.now_price))
    }
}

#[cfg(test)]
mod tests {
    use super::fixed;

    #[test]
    fn sched_level1_line_numbers_never_print_minus_zero() {
        assert_eq!(fixed(-1e-12, 2), "0.00");
        assert_eq!(fixed(-0.0, 1), "0.0");
        assert_eq!(fixed(-0.004, 2), "0.00");
        assert_eq!(fixed(-0.006, 2), "-0.01");
        assert_eq!(fixed(12.345, 1), "12.3");
    }
}
