//! Panes standing for agents in a test: a socket each, a registry
//! record, a row in the pane table; and what a test asks of the record
//! about them.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use marspot_peer::envelope::{self, Header, Mode};
use marspot_peer::frame::{self, Priority};
use marspot_peer::json::Value;
use marspot_peer::panes;

use super::{Fixture, listen};

pub const OWNER: &str = "/test-owner";

pub struct Session {
    pub pid: i32,
    pub socket: PathBuf,
    pub rx: Receiver<String>,
}

pub fn session(f: &mut Fixture, name: &str) -> Session {
    let pid = f.agent().pid;
    let socket = f.dir.join(format!("{name}.sock"));
    let rx = listen(&socket);
    f.record(pid, &socket);
    Session { pid, socket, rx }
}

/// The pane table: each pane `(base, code, agent, session)`; both open.
pub fn panes_are(f: &Fixture, rows: &[(&str, u16, &str, &Session)]) {
    let me = std::process::id() as i32;
    let row = |(base, code, agent, s): &(&str, u16, &str, &Session)| {
        let address = panes::address_for(&f.dir, OWNER, *code);
        format!(r#"{{"name":"{base}","pid":{},"socket":"{}","code":{code},"base":"{base}","agent":"{agent}","address":"{}"}}"#, s.pid, s.socket.display(), address.display())
    };
    let text = format!(r#"{{"owner":"{OWNER}","pid":{me},"procStart":"{}","panes":[{}]}}"#, marspot_peer::proc::lstart(me).unwrap(), rows.iter().map(row).collect::<Vec<_>>().join(","));
    std::fs::write(panes::path_for(&f.sessions, OWNER), text).unwrap();
    let codes: Vec<String> = rows.iter().map(|r| r.1.to_string()).collect();
    f.ask(&format!(r#"{{"op":"panes","owner":"{OWNER}","open":[{}]}}"#, codes.join(",")));
}

pub fn addr(f: &Fixture, code: u16) -> PathBuf {
    panes::address_for(&f.dir, OWNER, code)
}

pub fn ask(from: &Session, name: &str, body: &str, id: &str) -> String {
    let from = format!("uds:{}", from.socket.display());
    let h = Header { from: from.clone(), from_name: Some(name.into()), from_mode: Some(Mode::Bypass) };
    frame::user_line(&envelope::encode(&h, body), &from, Priority::Next, id)
}

/// A Claude transcript that took up messages `ids`.
pub fn transcript(f: &Fixture, name: &str, ids: &[&str]) -> PathBuf {
    let p = f.dir.join(format!("{name}.jsonl"));
    let lines: String = ids.iter().map(|id| format!(r#"{{"type":"attachment","attachment":{{"type":"queued_command","origin":{{"kind":"peer","msg_id":"{id}"}}}}}}"#) + "\n").collect();
    std::fs::write(&p, lines).unwrap();
    p
}

pub fn turn(f: &Fixture, pane: &Path, session: &str, event: &str, t: Option<&Path>, text: Option<&str>) -> Value {
    let mut req = format!(r#"{{"op":"turn","pane":"uds:{}","session":"{session}","event":"{event}","name":"pane","mode":"bypass""#, pane.display());
    if let Some(t) = t {
        req.push_str(&format!(r#","transcript":"{}""#, t.display()));
    }
    if let Some(text) = text {
        req.push_str(&format!(r#","text":"{text}""#));
    }
    req.push('}');
    f.ask(&req)
}

pub fn phase(f: &Fixture, id: &str) -> Option<String> {
    let open = f.ask(r#"{"op":"open"}"#);
    open.get("open").unwrap().arr().iter().find(|m| m.str_at("id") == Some(id)).and_then(|m| m.str_at("phase").map(str::to_string))
}

pub fn body(v: &Value) -> envelope::Parsed {
    envelope::parse(v.at(&["message", "content"]).and_then(Value::str).unwrap()).unwrap()
}

/// The events the record holds for `id`, in order.
pub fn events(f: &Fixture, id: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut days: Vec<PathBuf> = std::fs::read_dir(f.dir.join("mail")).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "log")).collect();
    days.sort();
    for d in days {
        for l in std::fs::read_to_string(d).unwrap().lines() {
            let v = marspot_peer::json::parse(l).unwrap();
            if v.str_at("id") == Some(id) {
                out.push(v.str_at("ev").unwrap().to_string());
            }
        }
    }
    out
}

pub fn quiet(rx: &Receiver<String>) -> bool {
    rx.recv_timeout(Duration::from_millis(800)).is_err()
}
