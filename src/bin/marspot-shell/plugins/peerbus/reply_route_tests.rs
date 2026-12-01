//! A codex turn's answer to a question from another pane, against a
//! real worker, inbox and relay: the asking sessions are real processes
//! with their own registry records and listening sockets, in a pane
//! table written the way marspot writes it.

use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use marspot_chan::{channel, Receiver};
use std::time::Duration;

use marspot_peer::envelope::{self, Header, Mode};
use marspot_peer::frame::{self, Inbound, Priority};
use marspot_peer::json;
use marspot_peer::panes::{self, Pane, Table};

use super::moving_tests::{rig, Rig, SID, T};

const CODE: u16 = 4751;
/// The asking pane's id.
const PANE: u64 = 11;

/// A session in a pane: a live process, its record, its inbox.
struct Asker {
    proc: Child,
    socket: PathBuf,
    got: Receiver<String>,
}

impl Asker {
    fn start(sessions: &Path, root: &Path, tag: &str) -> Asker {
        let proc = Command::new("/bin/sleep").arg("60").spawn().unwrap();
        let pid = proc.id() as i32;
        let start = (0..250).find_map(|_| marspot_peer::proc::lstart(pid).or_else(|| {
            std::thread::sleep(Duration::from_millis(20));
            None
        }));
        let socket = root.join(format!("{tag}.sock"));
        let listener = UnixListener::bind(&socket).unwrap();
        let rec = format!(
            r#"{{"pid":{pid},"procStart":"{}","sessionId":"{tag}","messagingSocketPath":"{}"}}"#,
            start.expect("the stand-in shows up"),
            socket.display()
        );
        std::fs::write(sessions.join(format!("{pid}.json")), rec).unwrap();
        let (tx, got) = channel();
        std::thread::spawn(move || {
            for c in listener.incoming().flatten() {
                for l in BufReader::new(c).lines().map_while(Result::ok) {
                    let _ = tx.send(l);
                }
            }
        });
        Asker { proc, socket, got }
    }

    fn address(&self) -> String {
        format!("uds:{}", self.socket.display())
    }

    fn pane(&self, name: &str) -> Pane {
        let pid = self.proc.id() as i32;
        let socket = self.socket.display().to_string();
        Pane { name: name.into(), pid, socket, code: Some(CODE), base: Some(name.into()), agent: Some("claude".into()), shadow: false, routed: false, sid: Some(PANE), address: None }
    }

    /// The session ends: its process, and with it its inbox.
    fn end(&mut self) {
        let _ = self.proc.kill();
        let _ = self.proc.wait();
        let _ = std::fs::remove_file(&self.socket);
    }

    /// The body of the one message that arrives in a few seconds.
    fn received(&self) -> Option<String> {
        let l = self.got.recv_timeout(Duration::from_secs(5)).ok()?;
        let Ok(Inbound::User(f)) = frame::parse_line(&l) else { panic!("not a user frame: {l}") };
        Some(envelope::parse(&f.content).expect("an envelope").body)
    }
}

impl Drop for Asker {
    fn drop(&mut self) {
        self.end();
    }
}

fn panes_table(root: &Path, panes: Vec<Pane>) {
    let me = std::process::id() as i32;
    let table = Table { owner: root.display().to_string(), pid: me, proc_start: marspot_peer::proc::lstart(me).unwrap(), panes };
    panes::write(&table).unwrap();
}

/// The registry directory, under the rig's home.
fn sessions(r: &Rig) -> PathBuf {
    let d = r.root.join(".claude").join("sessions");
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// `a` asks the codex pane; returns what codex was given.
fn ask(r: &mut Rig, a: &Asker, id: &str) -> String {
    let from = a.address();
    let h = Header { from: from.clone(), from_name: Some("asker".into()), from_mode: Some(Mode::Bypass) };
    let line = frame::user_line(&envelope::encode(&h, "which port does\nthe relay use?"), &from, Priority::Next, id);
    let Ok(Inbound::User(f)) = frame::parse_line(&line) else { panic!("a user frame") };
    let key = r.w.bindings[&SID].key;
    r.w.deliver(key, f, None);
    r.daemon.state.lock().unwrap().inputs.last().cloned().expect("handed to codex")
}

fn note(r: &mut Rig, method: &str, params: &str) {
    let msg = json::parse(&format!(r#"{{"method":"{method}","params":{params}}}"#)).unwrap();
    r.w.on_note(&r.home.clone(), &msg);
}

/// The turn the question started runs, maybe sends a message itself,
/// and ends with its final answer.
fn turn(r: &mut Rig, id: &str, sent_to: Option<&str>) {
    note(r, "turn/started", &format!(r#"{{"threadId":"{T}","turn":{{"id":"t1"}}}}"#));
    let item = |i: &str| format!(r#"{{"threadId":"{T}","turnId":"t1","item":{i}}}"#);
    note(r, "item/completed", &item(&format!(r#"{{"type":"userMessage","id":"u","clientId":"{id}","content":[]}}"#)));
    if let Some(to) = sent_to {
        let call = format!(r#"{{"type":"mcpToolCall","id":"x","server":"marspot","tool":"SendMessage","status":"completed","arguments":{{"to":"{to}","message":"port 7"}}}}"#);
        note(r, "item/completed", &item(&call));
    }
    note(r, "item/completed", &item(r#"{"type":"agentMessage","id":"m","text":"port 7","phase":"final_answer"}"#));
    note(r, "turn/completed", &format!(r#"{{"threadId":"{T}","turn":{{"id":"t1","status":"completed"}}}}"#));
}

fn inputs(r: &Rig) -> Vec<String> {
    r.daemon.state.lock().unwrap().inputs.clone()
}

#[test]
fn a_question_names_the_askers_pane_to_answer_to_and_the_answer_arrives() {
    let mut r = rig();
    let dir = sessions(&r);
    let a = Asker::start(&dir, &r.root, "a");
    panes_table(&r.root, vec![a.pane("asker")]);
    let given = ask(&mut r, &a, "q1");
    assert!(given.contains(r#"to="asker#4751""#), "{given}");
    turn(&mut r, "q1", None);
    let body = a.received().expect("the asker gets the answer");
    assert!(body.starts_with("(Relayed by marspot") && body.ends_with("port 7"), "{body}");
    let told = inputs(&r);
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(told[1].contains("已自动送到 asker#4751") && !told[1].contains("结束"), "{}", told[1]);
}

/// The asking session restarted in the same pane while codex worked:
/// the answer goes to the session in the pane now.
#[test]
fn an_answer_whose_asker_restarted_reaches_the_pane_s_new_session() {
    let mut r = rig();
    let dir = sessions(&r);
    let mut old = Asker::start(&dir, &r.root, "old");
    panes_table(&r.root, vec![old.pane("asker")]);
    ask(&mut r, &old, "q2");
    old.end();
    let new = Asker::start(&dir, &r.root, "new");
    panes_table(&r.root, vec![new.pane("asker-d1")]);
    turn(&mut r, "q2", None);
    let body = new.received().expect("the pane's new session gets the answer");
    assert!(body.contains("earlier session in your pane") && body.contains("q2") && body.contains("which port does the relay use?"), "{body}");
    assert!(body.ends_with("port 7"), "{body}");
    let told = inputs(&r);
    assert!(told[1].contains("已自动送到 asker#4751 里现在的会话"), "{}", told[1]);
}

#[test]
fn an_answer_nobody_can_take_is_said_not_to_have_arrived() {
    let mut r = rig();
    let dir = sessions(&r);
    let mut a = Asker::start(&dir, &r.root, "gone");
    panes_table(&r.root, vec![a.pane("asker")]);
    ask(&mut r, &a, "q3");
    a.end();
    turn(&mut r, "q3", None);
    let told = inputs(&r);
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(told[1].contains("没送到") && told[1].contains("SendMessage"), "{}", told[1]);
    assert!(!told[1].contains("已自动送到"), "{}", told[1]);
}

/// The agent answered to the pane itself: nothing is sent twice and
/// nothing more is said in the pane; the tool's result said it there.
#[test]
fn an_answer_sent_to_the_pane_by_the_agent_is_not_sent_again() {
    let mut r = rig();
    let dir = sessions(&r);
    let a = Asker::start(&dir, &r.root, "self");
    panes_table(&r.root, vec![a.pane("asker")]);
    ask(&mut r, &a, "q4");
    turn(&mut r, "q4", Some("claude:asker#4751"));
    assert_eq!(a.received(), None, "no forwarded copy");
    assert_eq!(inputs(&r).len(), 1, "only the question was handed over");
}

/// The same with the pane named without its code, with and without the
/// agent in front: no forwarded copy is even tried.
#[test]
fn an_answer_sent_to_the_pane_s_bare_name_is_not_sent_again() {
    for to in ["claude:asker", "asker"] {
        let mut r = rig();
        let dir = sessions(&r);
        let a = Asker::start(&dir, &r.root, "bare");
        panes_table(&r.root, vec![a.pane("asker")]);
        ask(&mut r, &a, "q5");
        turn(&mut r, "q5", Some(to));
        assert_eq!(inputs(&r).len(), 1, "{to}: only the question was handed over");
    }
}

/// The asking pane closed and a new, unrelated pane got its code: the
/// answer is not handed to that pane's session, and the answering
/// session is told it reached nobody.
#[test]
fn an_answer_whose_asker_s_code_went_to_another_pane_is_not_delivered() {
    let mut r = rig();
    let dir = sessions(&r);
    let mut old = Asker::start(&dir, &r.root, "closed");
    panes_table(&r.root, vec![old.pane("asker")]);
    ask(&mut r, &old, "q6");
    old.end();
    let stranger = Asker::start(&dir, &r.root, "stranger");
    panes_table(&r.root, vec![Pane { sid: Some(PANE + 1), ..stranger.pane("other") }]);
    turn(&mut r, "q6", None);
    assert_eq!(stranger.received(), None, "the new pane's session gets nothing");
    let told = inputs(&r);
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(told[1].contains("没送到") && told[1].contains("已经关闭") && told[1].contains("other#4751"), "{}", told[1]);
    assert!(!told[1].contains("已自动送到"), "{}", told[1]);
}

/// The agent sent to `asker`, which by the time the turn ends is not
/// the asker's pane as the sending side resolves it: the answer is
/// still owed and goes to the asker.
fn bare_name_missed(others: impl Fn(&Asker) -> Vec<Pane>, asker_now: &str) {
    let mut r = rig();
    let dir = sessions(&r);
    let a = Asker::start(&dir, &r.root, "a");
    let other = Asker::start(&dir, &r.root, "other");
    panes_table(&r.root, vec![a.pane("asker")]);
    ask(&mut r, &a, "q7");
    let mut table = vec![a.pane(asker_now)];
    table.extend(others(&other));
    panes_table(&r.root, table);
    turn(&mut r, "q7", Some("asker"));
    let body = a.received().expect("the asker gets the answer");
    assert!(body.ends_with("port 7"), "{body}");
    assert_eq!(other.received(), None, "the other pane gets no forwarded copy");
    let told = inputs(&r);
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(told[1].contains("已自动送到 "), "{}", told[1]);
}

/// Two panes are called `asker`: a send to `asker` is refused as
/// ambiguous, so it is not the answer.
#[test]
fn a_bare_name_two_panes_share_is_not_the_answer() {
    bare_name_missed(|o| vec![Pane { code: Some(CODE + 1), sid: Some(PANE + 1), ..o.pane("asker") }], "asker");
}

/// The asker's pane is called `new` now and another pane `asker`: a
/// send to `asker` reached that pane, not the asker.
#[test]
fn a_bare_name_another_pane_has_now_is_not_the_answer() {
    bare_name_missed(|o| vec![Pane { code: Some(5000), sid: Some(PANE + 1), ..o.pane("asker") }], "new");
}
