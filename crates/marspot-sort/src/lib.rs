//! marspot-sort: stable sorting without a copy of the sort per call site.
//!
//! `slice::sort_by` and its siblings are instantiated once for every
//! distinct comparison closure, a few kilobytes each.  Here the sort
//! itself runs once, over positions, with the comparison behind a
//! `dyn` call; what stays generic is a short wrapper and the pass that
//! moves the elements into place.  The price is one allocation of
//! `len` positions and an indirect call per comparison, so this is for
//! code off the per-frame and per-byte paths.
//!
//! Every function is stable, including where it stands in for
//! `sort_unstable*`: a stable order is one of the orders an unstable
//! sort may produce.

use std::cmp::Ordering;

/// `v.sort_by(cmp)`
pub fn by<T>(v: &mut [T], mut cmp: impl FnMut(&T, &T) -> Ordering) {
    if v.len() < 2 {
        return;
    }
    let order = positions(v.len(), &mut |a, b| cmp(&v[a], &v[b]));
    place(v, order);
}

/// `v.sort_by_key(key)`
pub fn by_key<T, K: Ord>(v: &mut [T], mut key: impl FnMut(&T) -> K) {
    by(v, |a, b| key(a).cmp(&key(b)));
}

/// `v.sort()`
pub fn all<T: Ord>(v: &mut [T]) {
    by(v, T::cmp);
}

/// The positions `0..len` in the stable order `cmp` gives them.
fn positions(len: usize, cmp: &mut dyn FnMut(usize, usize) -> Ordering) -> Vec<usize> {
    let mut order: Vec<usize> = (0..len).collect();
    order.sort_by(|&a, &b| cmp(a, b));
    order
}

/// Moves `v[order[i]]` to `v[i]` for every `i`, one cycle at a time.
fn place<T>(v: &mut [T], mut order: Vec<usize>) {
    const DONE: usize = usize::MAX;
    for start in 0..v.len() {
        let mut at = start;
        // the element first at `start` travels along the cycle and is in
        // place when the cycle closes
        loop {
            let from = order[at];
            order[at] = DONE;
            if from == start || from == DONE {
                break;
            }
            v.swap(at, from);
            at = from;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lcg(seed: &mut u64) -> u64 {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        *seed >> 33
    }

    #[test]
    fn keeps_ties_in_order_like_std() {
        let mut seed = 7;
        for len in [0, 1, 2, 3, 7, 31, 32, 33, 200, 1000] {
            let v: Vec<(u64, usize)> = (0..len).map(|i| (lcg(&mut seed) % 5, i)).collect();
            let mut want = v.clone();
            want.sort_by_key(|e| e.0);
            let mut got = v.clone();
            by_key(&mut got, |e| e.0);
            assert_eq!(got, want, "len {len}");
        }
    }

    #[test]
    fn by_and_all_agree_with_std() {
        let mut seed = 11;
        let v: Vec<u64> = (0..500).map(|_| lcg(&mut seed) % 97).collect();
        let mut want = v.clone();
        want.sort();
        let mut got = v.clone();
        all(&mut got);
        assert_eq!(got, want);
        let mut rev = v.clone();
        by(&mut rev, |a, b| b.cmp(a));
        want.reverse();
        assert_eq!(rev, want);
    }

    #[test]
    fn moves_owned_elements_without_loss() {
        let mut v: Vec<String> = ["d", "b", "a", "c", "b"].iter().map(|s| s.to_string()).collect();
        by(&mut v, |a, b| a.cmp(b));
        assert_eq!(v, ["a", "b", "b", "c", "d"]);
    }

    #[test]
    fn f64_total_order_like_std() {
        let mut v = vec![3.5, -1.0, f64::NAN, 0.0, -0.0, 2.0];
        let mut want = v.clone();
        want.sort_by(f64::total_cmp);
        by(&mut v, f64::total_cmp);
        assert_eq!(format!("{v:?}"), format!("{want:?}"));
    }
}
