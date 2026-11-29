//! Every way a pane's parent, its place or its row changes, in seeded
//! random orders, against real sessions: setting and clearing a parent,
//! a pane opened under another, a helper started under one, a move into
//! a window and into the shadows, a close, a core that starts again with
//! the shell's records to come, and one swapped in while the shell keeps
//! them, either with its other windows restored only after it first
//! counted, the user typing, a window minimized and back, a row cleared and
//! its pane running again.  The shell's records come late, or under the
//! wrong top pane.  After every step what the title counts, what the
//! strip and the helper panel list, the sidebar's tree, count and dots
//! follow from the panes' state alone, a pane that was shown stays shown
//! when its parent changes, and a cleared row stays cleared until its
//! pane runs again, across restarts.

use super::family_check::{check, listed, Branches};
use super::family_world::{all_panes, drawn_at, parent_of, Rng, World};
use super::super::*;
use crate::shadows::tests::{drive, sandbox, wait_for};
use marspot::shell_proto::PlaceWhere;
use marspot_term::session_registry as reg;

const OPS: [&str; 16] = [
    "open", "open", "parent", "parent", "top", "move", "close", "restart", "speak", "speak", "type", "type", "untype", "minimize",
    "clear", "rerun",
];

/// What a step is taken over: the panes now.
struct Now {
    panes: Vec<u64>,
    tops: Vec<u64>,
    kids: Vec<u64>,
}

impl Now {
    fn of(app: &CoreApp) -> Self {
        let panes = all_panes(app);
        let tops = panes.iter().copied().filter(|p| parent_of(app, *p).is_none()).collect();
        let kids = panes.iter().copied().filter(|p| parent_of(app, *p).is_some()).collect();
        Now { panes, tops, kids }
    }

    fn childless(&self, w: &World) -> Vec<u64> {
        self.tops.iter().copied().filter(|t| *t != w.base[0] && w.app.pane_control.shadows.family.count(*t) == 0).collect()
    }
}

/// Make a top pane the child of another where it is shown, or a child a
/// top pane again.
fn reparent(w: &mut World, rng: &mut Rng, now: &Now, step: usize, top: bool) -> bool {
    let from = if top { now.kids.clone() } else { now.childless(w) };
    let Some(child) = rng.pick(&from) else { return false };
    let others: Vec<u64> = now.tops.iter().copied().filter(|t| *t != child).collect();
    let parent = if top { 0 } else { rng.pick(&others).unwrap() };
    let was = drawn_at(&w.app, child);
    let said = w.place(child, PlaceWhere::Parent, parent);
    assert_eq!(parent_of(&w.app, child).unwrap_or(0), parent, "step {step}: {child} under {parent}: {said}, ops {:?}", w.ops);
    assert_eq!(drawn_at(&w.app, child), was, "step {step}: a change of parent leaves {child} where it is shown");
    true
}

fn move_one(w: &mut World, rng: &mut Rng, now: &Now) -> bool {
    let Some(child) = rng.pick(&now.kids) else { return false };
    if w.app.shadow_index(child).is_some() {
        let root = w.app.pane_control.shadows.family.root(child);
        w.place(child, PlaceWhere::Window, root);
    } else {
        let parent = parent_of(&w.app, child).unwrap();
        w.place(child, PlaceWhere::Shadow, parent);
    }
    true
}

/// Close a child; a helper's row the strip listed stays listed, as gone,
/// whatever the shell says yet.
fn close_one(w: &mut World, rng: &mut Rng, now: &Now, seen: &mut Branches) -> bool {
    let fam = &w.app.pane_control.shadows.family;
    let records = &w.app.pane_control.strips;
    let helper = |k: u64| records.of(fam.root(k)).is_some_and(|r| r.rows.iter().any(|x| x.sid == k && !x.plain));
    let closable: Vec<u64> = now.kids.iter().copied().filter(|k| !w.base.contains(k)).collect();
    let helpers: Vec<u64> = closable.iter().copied().filter(|k| helper(*k)).collect();
    let Some(child) = rng.pick(if helpers.is_empty() { &closable } else { &helpers }) else { return false };
    let (root, helper) = (fam.root(child), helper(child));
    let kept = helper && listed(&w.app, root).contains(&child);
    w.app.close_anywhere(child, false);
    let (app, rx) = (&mut w.app, &w.rx);
    wait_for("the closed pane's session ended", || {
        drive(app, rx);
        reg::read_session_entry(child).is_err()
    });
    w.turn();
    if kept {
        assert!(listed(&w.app, root).contains(&child), "the closed helper {child} is still listed under {root}, as gone");
        seen.closed_kept += 1;
    }
    true
}

/// The user types in a top pane in a window, its strip not drawn, as a
/// pane opens under it.
fn type_under(w: &mut World, rng: &mut Rng, now: &Now) -> bool {
    let bare = |t: &u64| w.app.find_window_pane_by_sid(*t).is_some() && !w.app.strips.drawn(*t);
    let shown: Vec<u64> = now.tops.iter().copied().filter(bare).collect();
    let Some(p) = rng.pick(&shown).filter(|_| now.panes.len() < 6) else { return false };
    w.open(p, rng.below(2) == 0);
    w.app.strips.typed(p);
    true
}

fn minimize(w: &mut World, rng: &mut Rng) -> bool {
    let window = w.app.windows[rng.below(w.app.windows.len())].window_id;
    let down = !w.app.pane_control.shadows.minimized.contains(&window);
    w.app.window_minimized(window, down);
    true
}

/// Clear a row listed in a strip, as `x` does.
fn clear(w: &mut World, rng: &mut Rng, now: &Now, cleared: &mut Vec<(u64, u64)>) -> bool {
    let rows: Vec<u64> = now.tops.iter().flat_map(|t| listed(&w.app, *t)).collect();
    let Some(sid) = rng.pick(&rows) else { return false };
    cleared.retain(|c| c.0 != sid);
    cleared.push((sid, w.app.pane_control.strips.run_of(sid)));
    w.app.dismiss_row(sid);
    true
}

/// A pane whose row was cleared runs again, and the shell says so.
fn rerun(w: &mut World, rng: &mut Rng, cleared: &mut Vec<(u64, u64)>) -> bool {
    let live: Vec<u64> = cleared.iter().map(|c| c.0).filter(|s| parent_of(&w.app, *s).is_some()).collect();
    let Some(sid) = rng.pick(&live) else { return false };
    let run = w.runs.get(&sid).copied().unwrap_or(sid) + 1_000;
    w.runs.insert(sid, run);
    w.speak(rng);
    let root = w.app.pane_control.shadows.family.root(sid);
    let described = w.said.iter().any(|r| r.rows.iter().any(|x| x.sid == sid));
    if !described && let Some(r) = w.said.iter_mut().find(|r| r.root_sid == root) {
        r.rows.push(super::family_world::row(sid, run, true));
        w.app.take_helper_strip(r.clone());
    }
    cleared.retain(|c| c.0 != sid);
    true
}

/// A row cleared stays so while its pane is described in the run it was
/// cleared in or in none, and one whose pane ran again is listed.
fn check_cleared(w: &World, step: usize, cleared: &[(u64, u64)]) {
    let tops = Now::of(&w.app).tops;
    for &(sid, run) in cleared {
        let now = w.app.pane_control.strips.run_of(sid);
        if run == 0 || now == 0 || now == run {
            assert!(tops.iter().all(|t| !listed(&w.app, *t).contains(&sid)), "step {step}: cleared {sid} is listed, ops {:?}", w.ops);
        }
    }
}

fn step_once(w: &mut World, rng: &mut Rng, step: usize, seen: &mut Branches, cleared: &mut Vec<(u64, u64)>) -> Option<&'static str> {
    let now = Now::of(&w.app);
    let op = rng.below(OPS.len());
    let took = match op {
        0 | 1 if now.panes.len() < 6 => {
            let parent = rng.pick(&now.tops).unwrap();
            w.open(parent, rng.below(2) == 0);
            true
        }
        0 | 1 => false,
        2..=4 => reparent(w, rng, &now, step, op == 4),
        5 => move_one(w, rng, &now),
        6 => close_one(w, rng, &now, seen),
        7 => {
            w.restart(rng.below(2) == 0, step.is_multiple_of(2));
            true
        }
        10 | 11 => type_under(w, rng, &now),
        12 => {
            w.app.strips.typed.values_mut().for_each(|t| *t -= Duration::from_millis(1_100));
            true
        }
        13 => minimize(w, rng),
        14 => clear(w, rng, &now, cleared),
        15 => rerun(w, rng, cleared),
        _ => {
            w.speak(rng);
            true
        }
    };
    took.then_some(OPS[op])
}

fn run(seed: u64, steps: usize) {
    let mut sb = sandbox();
    let mut w = World::new(&mut sb);
    let mut rng = Rng(seed);
    let (mut seen, mut cleared) = (Branches::default(), Vec::new());
    let started = Instant::now();
    for step in 0..steps {
        let Some(label) = step_once(&mut w, &mut rng, step, &mut seen, &mut cleared) else { continue };
        w.ops.push(label);
        w.wait_reads();
        w.turn();
        check(&mut w, step, &mut seen);
        check_cleared(&w, step, &cleared);
    }
    eprintln!("seed {seed:#x}: {} steps in {:?}, {seen:?}", w.ops.len(), started.elapsed());
    for kind in OPS {
        assert!(w.ops.contains(&kind), "seed {seed:#x} never took a step of {kind}: {:?}", w.ops);
    }
    let b = &seen;
    let all = [b.typing, b.own_list, b.minimized, b.drawn, b.closed_kept];
    assert!(all.iter().all(|n| *n > 0), "seed {seed:#x} missed a way a strip is held back or drawn: {seen:?}");
}

#[test]
fn pane_family_whatever_the_path_what_is_shown_follows_the_state_seed_1() {
    run(0x9E37_79B9_7F4A_7C15, 160);
}

#[test]
fn pane_family_whatever_the_path_what_is_shown_follows_the_state_seed_2() {
    run(0xD1B5_4A32_D192_ED03, 160);
}

#[test]
fn pane_family_whatever_the_path_what_is_shown_follows_the_state_seed_3() {
    run(0x2545_F491_4F6C_DD1D, 160);
}

#[test]
fn pane_family_whatever_the_path_what_is_shown_follows_the_state_seed_4() {
    run(0x6A09_E667_F3BC_C908, 160);
}
