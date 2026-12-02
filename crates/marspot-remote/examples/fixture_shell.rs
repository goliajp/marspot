//! A stand-in for the shell's control socket, for testing remote
//! clients where no marspot runs (a Linux machine with a browser).
//!
//! `fixture_shell <control.sock> <claude record> <lines at first> <ms per line> <snapshot size>`
//!
//! It holds three panes (a Claude Code pane holding session `demo`, a
//! shell, and a shadow pane under the first) and folds the record with
//! the same fold the shell uses: the first lines at once, then one more
//! line every `ms per line` once a conversation is followed.  When the
//! record is all read, the Claude pane turns idle.  It answers the four
//! requests marspot-remote makes, in the shell's words:
//! `events.subscribe`, `convo.subscribe` (the newest `snapshot size`
//! messages, then a line per change), and `convo.read` (a page before a
//! message, or one message in full).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use marspot_adapters::claude::convo::convo_fold;
use marspot_agent::types::convo::{CallStatus, ConvoCaps, ConvoFold, ConvoMsg, ConvoRole, ConvoSink};
use marspot_json::{Value, obj};

const SESSION: &str = "demo";

#[derive(Default)]
struct Model {
    msgs: Vec<ConvoMsg>,
    rev: u64,
    /// The messages new or changed at each revision.
    changes: Vec<(u64, Vec<u64>)>,
    done: bool,
    followed: bool,
}

type Shared = Arc<(Mutex<Model>, Condvar)>;

struct Sink<'a>(&'a mut Vec<ConvoMsg>, &'a mut Vec<u64>);

impl ConvoSink for Sink<'_> {
    fn message(&mut self, m: ConvoMsg) {
        self.1.push(m.seq);
        self.0.push(m);
    }
    fn status(&mut self, seq: u64, s: CallStatus) {
        if let Some(m) = self.0.iter_mut().find(|m| m.seq == seq) {
            m.status = Some(s);
            self.1.push(seq);
        }
    }
}

fn panes(done: bool) -> Value {
    let claude = obj([
        ("id", 1i64.into()),
        ("cell", "w(1,0,0)".into()),
        ("name", "claude-demo".into()),
        ("cwd", "/work/demo".into()),
        ("state", if done { "awaiting_user" } else { "busy:tool" }.into()),
        ("agent", "claude".into()),
        ("session", SESSION.into()),
    ]);
    let shell = obj([("id", 2i64.into()), ("cell", "w(1,1,0)".into()), ("name", "build".into()), ("cwd", "/work/demo".into()), ("state", "empty".into())]);
    let shadow = obj([
        ("id", 3i64.into()),
        ("cell", "w(1,0,1)".into()),
        ("name", "review".into()),
        ("cwd", "/work/demo".into()),
        ("state", "busy:tool_awaiting_approval".into()),
        ("agent", "codex".into()),
        ("shadow", true.into()),
        ("parent", 1i64.into()),
    ]);
    obj([("panes", Value::Arr(vec![claude, shell, shadow]))])
}

fn msg_json(m: &ConvoMsg) -> Value {
    let role = match m.role {
        ConvoRole::User => "user",
        ConvoRole::Assistant => "assistant",
        ConvoRole::ToolCall => "tool_call",
        ConvoRole::ToolResult => "tool_result",
        ConvoRole::Notice => "notice",
    };
    let status = m.status.map_or(Value::Null, |s| {
        match s {
            CallStatus::Running => "running",
            CallStatus::Done => "done",
            CallStatus::Failed => "failed",
            CallStatus::Refused => "refused",
        }
        .into()
    });
    obj([
        ("seq", m.seq.to_string().into()),
        ("role", role.into()),
        ("at", (m.at as i64).into()),
        ("text", m.text.as_str().into()),
        ("tool", m.tool.as_str().into()),
        ("call_id", m.call_id.as_str().into()),
        ("status", status),
        ("truncated", m.truncated.into()),
        ("full_len", (m.full_len as i64).into()),
    ])
}

fn view(m: &Model, msgs: &[ConvoMsg], snapshot: bool, older: bool) -> Value {
    obj([
        ("pane", 1i64.into()),
        ("session", SESSION.into()),
        ("epoch", "7".into()),
        ("rev", m.rev.to_string().into()),
        ("snapshot", snapshot.into()),
        ("older", older.into()),
        ("msgs", Value::Arr(msgs.iter().map(msg_json).collect())),
    ])
}

fn ok(w: &mut UnixStream, v: Value) -> bool {
    w.write_all(format!("{}\n", obj([("ok", true.into()), ("result", v)]).to_json()).as_bytes()).is_ok()
}

fn feed(shared: &Shared, record: &[u8], first: usize, every: Duration) {
    let ends: Vec<usize> = record.iter().enumerate().filter(|(_, b)| **b == b'\n').map(|(i, _)| i + 1).collect();
    let mut st = ConvoFold::from_start();
    let (lock, cv) = &**shared;
    for (n, end) in ends.iter().enumerate() {
        if n >= first {
            let mut m = lock.lock().unwrap();
            while !m.followed {
                m = cv.wait(m).unwrap();
            }
            drop(m);
            std::thread::sleep(every);
        }
        let mut m = lock.lock().unwrap();
        let mut changed = Vec::new();
        convo_fold(&record[st.at as usize..*end], &mut st, &ConvoCaps::DEFAULT, &mut Sink(&mut m.msgs, &mut changed));
        if !changed.is_empty() {
            m.rev += 1;
            let rev = m.rev;
            m.changes.push((rev, changed));
        }
        cv.notify_all();
    }
    lock.lock().unwrap().done = true;
    cv.notify_all();
}

fn arg<'a>(req: &'a Value, k: &str) -> Option<&'a str> {
    req.get("args")?.str_at(k)
}

fn serve(shared: &Shared, c: UnixStream, snapshot: usize) {
    let mut r = BufReader::new(c.try_clone().unwrap());
    let mut w = c;
    let mut line = String::new();
    if r.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let Ok(req) = marspot_json::parse(&line) else { return };
    let (lock, cv) = &**shared;
    match req.str_at("op").unwrap_or("") {
        "events.subscribe" => {
            let mut done = lock.lock().unwrap().done;
            if !ok(&mut w, panes(done)) {
                return;
            }
            // the pane turns idle once the record is read; a hang-up ends this
            let _ = w.set_write_timeout(Some(Duration::from_secs(10)));
            let mut m = lock.lock().unwrap();
            while !done {
                m = cv.wait(m).unwrap();
                done = m.done;
            }
            drop(m);
            let _ = w.write_all(format!("{}\n", panes(true).to_json()).as_bytes());
            let _ = r.read_line(&mut line);
        }
        "convo.subscribe" => {
            let mut m = lock.lock().unwrap();
            m.followed = true;
            cv.notify_all();
            let start = m.msgs.len().saturating_sub(snapshot);
            let first = view(&m, &m.msgs[start..], true, start > 0);
            let mut seen = m.rev;
            drop(m);
            if !ok(&mut w, first) {
                return;
            }
            loop {
                let mut m = lock.lock().unwrap();
                while m.rev == seen && !m.done {
                    m = cv.wait(m).unwrap();
                }
                if m.rev == seen {
                    break;
                }
                let seqs: Vec<u64> = m.changes.iter().filter(|(r, _)| *r > seen).flat_map(|(_, s)| s.iter().copied()).collect();
                let msgs: Vec<ConvoMsg> = m.msgs.iter().filter(|x| seqs.contains(&x.seq)).cloned().collect();
                seen = m.rev;
                let v = view(&m, &msgs, false, false);
                drop(m);
                if w.write_all(format!("{}\n", v.to_json()).as_bytes()).is_err() {
                    return;
                }
            }
            let _ = r.read_line(&mut line);
        }
        "convo.read" => {
            let m = lock.lock().unwrap();
            let limit = req.get("args").and_then(|a| a.get("limit")).and_then(Value::i64).unwrap_or(50).max(1) as usize;
            if let Some(seq) = arg(&req, "expand").and_then(|s| s.parse::<u64>().ok()) {
                let one: Vec<ConvoMsg> = m.msgs.iter().filter(|x| x.seq == seq).cloned().collect();
                let v = obj([("pane", 1i64.into()), ("session", SESSION.into()), ("expanded", true.into()), ("msgs", Value::Arr(one.iter().map(msg_json).collect()))]);
                let _ = ok(&mut w, v);
                return;
            }
            let before = arg(&req, "before").and_then(|s| s.parse::<u64>().ok()).unwrap_or(u64::MAX);
            let earlier: Vec<&ConvoMsg> = m.msgs.iter().filter(|x| x.seq < before).collect();
            let start = earlier.len().saturating_sub(limit);
            let page = Value::Arr(earlier[start..].iter().map(|x| msg_json(x)).collect());
            let _ = ok(&mut w, obj([("pane", 1i64.into()), ("session", SESSION.into()), ("older", (start > 0).into()), ("msgs", page)]));
        }
        _ => {
            let _ = w.write_all(b"{\"ok\":false,\"error\":\"forbidden\",\"message\":\"not served here\"}\n");
        }
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() != 5 {
        eprintln!("usage: fixture_shell <control.sock> <record> <lines at first> <ms per line> <snapshot size>");
        std::process::exit(2);
    }
    let num = |i: usize| a[i].parse::<u64>().unwrap_or_else(|e| panic!("{}: {e}", a[i]));
    let record = std::fs::read(&a[1]).expect("the record");
    let shared: Shared = Arc::new((Mutex::new(Model::default()), Condvar::new()));
    let _ = std::fs::remove_file(&a[0]);
    let listener = UnixListener::bind(&a[0]).expect("the control socket");
    let s = Arc::clone(&shared);
    let (first, every) = (num(2) as usize, Duration::from_millis(num(3)));
    std::thread::spawn(move || feed(&s, &record, first, every));
    let snapshot = num(4) as usize;
    for c in listener.incoming() {
        let Ok(c) = c else { continue };
        let s = Arc::clone(&shared);
        std::thread::spawn(move || serve(&s, c, snapshot));
    }
}
