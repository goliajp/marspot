//! A helper the shell closed for good, against the real message process:
//! from the helper's close through the shell's `pane_ended` report, a
//! question sent to it that no turn took up fails and the asking pane
//! hears once; one a turn took up is not failed, also when codex's
//! report of that turn reaches the message process after the close.

use marspot_peer::json::Value;
use marspot_peer::mail::event::short;
use marspot_peer::panes::{self, Pane, Table};
use marspot_term::test_env::ChildGuard;

use super::codex_mail_tests::{ASKER, CODEX, Claude, SID, question, send, wait, world_with};

const ASKER_SID: u64 = 11;
const GEMINI: u16 = 3003;
const GEMINI_SID: u64 = 31;

#[test]
fn a_closed_helper_fails_what_no_turn_took_up_and_its_asker_hears_once() {
    let w0 = world_with(&[("MARSPOT_TEST_MAIL_ENDED_GRACE_MS", "1500")]);
    let asker = Claude::start(&w0, "asker-1");
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    // the pane table under the name this shell writes it with, a gemini
    // pane beside the codex and claude ones
    let gemini = ChildGuard::new(std::process::Command::new("/bin/sleep").arg("60").spawn().unwrap());
    let mut rows = w.pane_table.clone();
    rows.push(Pane {
        name: "gem".into(),
        pid: gemini.id() as i32,
        socket: String::new(),
        code: Some(GEMINI),
        base: Some("gem".into()),
        agent: Some("gemini".into()),
        shadow: false,
        routed: false,
        sid: Some(GEMINI_SID),
        address: Some(w0.addr(GEMINI)),
    });
    let me = std::process::id() as i32;
    panes::write(&Table { owner: super::owner(), pid: me, proc_start: marspot_peer::proc::lstart(me).unwrap(), panes: rows }).unwrap();

    // the address the close reports is the one messages to the pane are
    // recorded under, and the one a claude or gemini hook reports turns at
    assert_eq!(super::pane_ended::address_of(SID), Some(format!("uds:{}", w0.addr(CODEX))));
    for (sid, code, pid) in [(ASKER_SID, ASKER, asker.proc.id() as i32), (GEMINI_SID, GEMINI, gemini.id() as i32)] {
        let address = super::pane_ended::address_of(sid);
        assert_eq!(address, Some(format!("uds:{}", w0.addr(code))), "sid {sid}");
        let (pane, _) = panes::served(pid).expect("the hook finds its pane");
        assert_eq!(pane.address.map(|a| format!("uds:{a}")), address, "sid {sid}: as its hook reports it");
    }

    for id in ["q-pe1", "q-pe2", "q-pe3"] {
        send(&w0.addr(CODEX), &question(&asker, id));
        assert!(wait(|| (w0.phase(id).as_deref() == Some("accepted")).then_some(())).is_some(), "{id} accepted");
    }
    // a turn took q-pe2 up before the close; one took q-pe3 up too, but
    // its report comes after the close
    w.codex_turn_started(SID, "t1", &["q-pe2".to_string()], true);
    assert_eq!(w0.phase("q-pe2").as_deref(), Some("started"));
    assert!(crate::plugins::helpers::close_helper(&w0.root.join("helpers"), SID), "closed");
    w.codex_turn_started(SID, "t2", &["q-pe3".to_string()], true);

    let told = asker.next(10).expect("the asker hears");
    let text = told.at(&["message", "content"]).and_then(Value::str).unwrap_or_default().to_string();
    assert!(text.contains(short("q-pe1")) && text.contains("failed") && text.contains("closed before it took the message up"), "{text}");
    assert!(asker.next(2).is_none(), "once, and of nothing a turn took up");
    assert_eq!(w0.phase("q-pe1"), None, "failed");
    assert_eq!(w0.phase("q-pe2").as_deref(), Some("started"), "left to its turn");
    assert_eq!(w0.phase("q-pe3").as_deref(), Some("started"), "its turn's late report still counts");
}
