//! The shell's pings: an ordinary one is answered on the spot, the one
//! before a retire only after the writer thread has written the web
//! pane record.

use super::*;
use crate::boot_assembly_tests::Sandbox;
use marspot::web_pane::registry::{self, Entry};
use std::time::Duration;

#[test]
fn web_pane_an_ordinary_ping_is_answered_at_once() {
    let (tx, rx) = marspot_term::mailbox::channel();
    let mut to_ack = Vec::new();
    ping(&tx, 7, false, &mut to_ack);
    assert_eq!(to_ack, vec![(MsgType::Pong, marspot::shell_proto::encode_pong(7))]);
    assert!(rx.try_recv().is_err(), "an ordinary ping went through the writer");
}

#[test]
fn web_pane_a_retire_ping_comes_back_once_the_record_is_written() {
    let _sb = Sandbox::new();
    let e = Entry { session: 51, page: 4, scroll: (0, 0), url: "file:///p.html".into() };
    registry::set(e.clone());
    registry::scrolled(51, (0, 640));
    let (tx, rx) = marspot_term::mailbox::channel();
    let mut to_ack = Vec::new();
    ping(&tx, 9, true, &mut to_ack);
    assert!(to_ack.is_empty(), "answered before the record was written");
    match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(CoreEvent::Ping(9, false)) => {}
        Ok(_) => panic!("something other than the ping came back"),
        Err(e) => panic!("the ping never came back: {e}"),
    }
    assert_eq!(registry::read(), vec![Entry { scroll: (0, 640), ..e }]);
}
