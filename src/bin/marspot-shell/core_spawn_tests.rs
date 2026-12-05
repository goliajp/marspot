use super::control_pair;
use marspot_term::fd_window::{Seen, child_inside_window};

/// A child another thread starts while the pair is not yet marked
/// close-on-exec must not take either end along.
#[test]
fn a_child_started_while_the_control_pair_is_made_inherits_neither_end() {
    let mut pair = None;
    let seen = child_inside_window(|between| {
        pair = Some(control_pair(|sp| between(sp[0])).expect("a socket pair"));
    });
    for fd in pair.unwrap() {
        unsafe { libc::close(fd) };
    }
    // plain: the window is real and std's own child lands in it
    assert_eq!(seen, Seen { plain: true, launched: false });
}
