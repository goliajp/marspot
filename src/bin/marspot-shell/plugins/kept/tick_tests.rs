//! A tick and the observer's count of changed walks: a walk that lands
//! while a tick reads is looked at on the next pass, not at the next
//! deadline.

use super::tests::{kimi_row, obs, plugin, session_dir, settled, world};
use super::*;
use marspot_term::kept_panes;

#[test]
fn a_walk_that_changed_while_a_tick_read_is_due_on_the_next_pass() {
    let w = world("kept-walks");
    session_dir(77);
    kept_panes::keep(kimi_row(Some(77))).unwrap();
    let mut p = plugin(&w.host);
    p.opened_here.insert(77);
    settled(&mut p, &w.host, &obs(&[77]));
    settled(&mut p, &w.host, &obs(&[77]));
    assert_eq!(p.tick_due(), TickDue::Event, "the agent started: nothing to do until something changes");
    // the observer publishes a walk that changed, then counts it, between the tick's two reads
    p.tick_with(&w.host, || {
        let o = Arc::new(obs(&[77]));
        crate::observe::changed();
        o
    });
    p.io.as_ref().unwrap().settle();
    assert_eq!(p.tick_due(), TickDue::Cadence, "the walk this pass did not see is looked at next");
    p.tick_with(&w.host, || Arc::new(obs(&[77])));
    p.io.as_ref().unwrap().settle();
    assert_eq!(p.tick_due(), TickDue::Event, "once: seen, it asks for no more passes");
}
