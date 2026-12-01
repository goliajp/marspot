//! The queue starts its runs through its owner.

use std::sync::Mutex;

use super::super::tests::{FakeIo, FakeState};
use super::*;
use crate::plugins::pty_op::Step;

/// The queue must not need a plugin's permissions to start a run.
///
/// This shipped: `pump` went through `PluginHost::begin_pane_session`,
/// which checks the *current plugin's* permissions — so the very
/// first CLI delivery was refused by the supervisor's own gate with
/// `missing permission`, and the text never reached the pane.  The
/// queue's owner is the authority; starting a run is its business.
#[test]
fn the_queue_starts_runs_through_its_owner_not_a_plugin_gate() {
    struct Owner {
        started: Mutex<Vec<u64>>,
    }
    impl OpHost for Owner {
        fn begin(&self, sid: u64, _s: Box<dyn PaneSession>) -> Result<(), String> {
            self.started.lock().unwrap().push(sid);
            Ok(())
        }
        fn log(&self, _l: LogLevel, _t: &str, _m: &str) {}
    }
    let state = Arc::new(FakeState::default());
    let mut ops = PtyOps::new(Arc::new(FakeIo(Arc::clone(&state))) as Arc<dyn PtyIo>);
    let owner = Owner { started: Mutex::new(Vec::new()) };
    ops.submit(390, PtyOp::new("cli.send").step(Step::paste("hi")));
    ops.pump(&owner);
    assert_eq!(*owner.started.lock().unwrap(), vec![390]);
    assert!(ops.is_busy(390));
}

/// The shell's queue tells which panes it holds when that changes, and
/// only then: a pass over the panes that changes nothing writes nothing.
#[test]
fn the_held_panes_are_published_only_when_they_change() {
    let state = Arc::new(FakeState::default());
    let mut ops = PtyOps::new(Arc::new(FakeIo(Arc::clone(&state))) as Arc<dyn PtyIo>).publishing_locks();
    let _table = locks::exclusive();
    locks::publish(std::iter::empty());
    ops.submit(391, PtyOp::new("cli.send").step(Step::paste("hi")));
    assert!(locks::held_since(391).is_some());

    // someone else's table: left alone by a pass that changes nothing
    locks::publish([999].into_iter());
    ops.retain(|_| true);
    assert!(locks::held_since(999).is_some() && locks::held_since(391).is_none());

    ops.submit(392, PtyOp::new("cli.send").step(Step::paste("hi")));
    assert!(locks::held_since(391).is_some() && locks::held_since(392).is_some());
    assert!(locks::held_since(999).is_none());
    ops.retain(|sid| sid != 391);
    assert!(locks::held_since(391).is_none() && locks::held_since(392).is_some());
    locks::publish(std::iter::empty());
}
