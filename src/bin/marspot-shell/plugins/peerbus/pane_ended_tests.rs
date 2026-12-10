//! A pane whose session the shell closed for good, against the real
//! message process: a question sent to it and not yet taken up fails at
//! once and the asking pane hears.

use marspot_peer::json::Value;
use marspot_peer::panes::{self, Table};

use super::codex_mail_tests::{CODEX, Claude, SID, question, send, wait, world};

#[test]
fn a_question_to_a_pane_closed_for_good_fails_at_once_and_the_asker_hears() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    // the pane table under the name this shell writes it with
    let me = std::process::id() as i32;
    panes::write(&Table { owner: super::owner(), pid: me, proc_start: marspot_peer::proc::lstart(me).unwrap(), panes: w.pane_table.clone() }).unwrap();
    let address = super::pane_ended::address_of(SID).expect("the pane has an address");
    assert_eq!(address, format!("uds:{}", w0.addr(CODEX)));

    // accepted, its hand-over begun, and never taken up
    send(&w0.addr(CODEX), &question(&asker, "q-pe1"));
    assert!(wait(|| (w0.phase("q-pe1").as_deref() == Some("accepted")).then_some(())).is_some(), "accepted");
    super::pane_ended::tell(&address);
    assert_eq!(w0.phase("q-pe1"), None, "failed at once");
    let told = asker.next(5).expect("the asker hears");
    let text = told.at(&["message", "content"]).and_then(Value::str).unwrap_or_default().to_string();
    assert!(text.contains("failed") && text.contains("closed before it took the message up"), "{text}");
    assert!(asker.next(1).is_none(), "once");
}
