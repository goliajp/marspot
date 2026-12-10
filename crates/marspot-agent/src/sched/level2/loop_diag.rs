//! Diagnostic records of the closed loop: what each search's plan
//! claimed of a switch, and the switches and refusals as they happened.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

/// What the latest plan said of a pane's first switch: when (hours
/// after the search) the run without it refuses the pane itself.
#[derive(Clone, Copy, Debug)]
pub(super) struct Claim {
    pub own_at: Option<f64>,
    /// Without the switch less with it: lapsed, lapse_after, -left_value,
    /// pi * reserve_taken, rewrites + lost_work, refused, unserved, money, eff.
    pub d: [f64; 9],
}

/// One executed switch: when, pane, to, the plan's claim.
#[derive(Clone, Copy, Debug)]
pub(super) struct Switched {
    pub at: i64,
    pub k: usize,
    pub to: u8,
    pub claim: Option<Claim>,
}

/// One refusal: when, pane, account, and whether the standing plan had a
/// first switch of the pane off that account then: 0 none, 1 window not
/// open yet, 2 window open.
#[derive(Clone, Copy, Debug)]
pub(super) struct Refused {
    pub at: i64,
    pub k: usize,
    pub on: u8,
    pub pending: u8,
}

thread_local! {
    pub(super) static ON: Cell<bool> = const { Cell::new(false) };
    pub(super) static CLAIMS: RefCell<HashMap<u64, Claim>> = RefCell::new(HashMap::new());
    pub(super) static SWITCHES: RefCell<Vec<Switched>> = const { RefCell::new(Vec::new()) };
    pub(super) static REFUSED: RefCell<Vec<Refused>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn reset(on: bool) {
    ON.set(on);
    CLAIMS.with(|c| c.borrow_mut().clear());
    SWITCHES.with(|c| c.borrow_mut().clear());
    REFUSED.with(|c| c.borrow_mut().clear());
}

/// From `finish::gain`: the first switch of pane `sid`.
pub(super) fn claim(sid: u64, h: usize, own_at: Option<f64>, d: [f64; 9]) {
    if !ON.get() || h != 0 {
        return;
    }
    let c = Claim { own_at, d };
    CLAIMS.with(|m| m.borrow_mut().insert(sid, c));
}

pub(super) fn switched(at: i64, k: usize, to: u8, planner: bool) {
    if !ON.get() {
        return;
    }
    let claim = if planner { CLAIMS.with(|m| m.borrow().get(&(k as u64)).copied()) } else { None };
    SWITCHES.with(|s| s.borrow_mut().push(Switched { at, k, to, claim }));
}

pub(super) fn refused(at: i64, k: usize, on: u8) {
    if ON.get() {
        REFUSED.with(|s| s.borrow_mut().push(Refused { at, k, on, pending: 0 }));
    }
}

/// Marks this step's refusals with the standing plan's pending first
/// switches.
pub(super) fn pending(at: i64, st: &super::standing::Standing) {
    if !ON.get() {
        return;
    }
    REFUSED.with(|s| {
        for r in s.borrow_mut().iter_mut().rev().take_while(|r| r.at == at) {
            if let Some(p) = st.switches.iter().find(|p| p.sid == r.k as u64 && p.order == 0 && p.from == r.on) {
                r.pending = if p.open_at <= at { 2 } else { 1 };
            }
        }
    });
}
