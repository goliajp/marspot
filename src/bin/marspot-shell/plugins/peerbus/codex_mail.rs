//! A Codex session as a recipient in the message record: the shell
//! reports what only it sees (the message process keeps the record and
//! decides what goes back to whom).
//!
//! - handed: `thread/queue/add` or `turn/steer` took the message.
//! - started: a turn took it up (`userMessage.clientId` is its id; a
//!   steered message is in the turn it was steered into).
//! - ended: the turn's end and its last text, from which the message
//!   process relays an answer when the turn sent none itself.
//!
//! A turn that ended while the shell was not listening (its image was
//! replaced, the app-server connection dropped) is read back once the
//! thread is followed again: every open message for the pane is looked
//! up in the thread's turns (`thread/read`), and one not yet in a turn
//! in its queue (`thread/queue/list`).

use marspot_peer::envelope;
use marspot_peer::frame::UserFrame;
use marspot_peer::json::{Value, obj};
use marspot_peer::mail::{letter, report};
use marspot_term::lx_info;

use super::codex_turns::{client_ids, text_of};
use super::mail_proc;
use super::worker::Worker;

/// How long a hand-over may be under way before the shell, reading
/// back, takes a message neither queued nor in a turn as never handed.
const HAND_SETTLE_MS: i64 = 150_000;

/// The pane to answer `f` at, named for the agent: its sender's pane,
/// when it came from one and is a question (not a relayed answer, not
/// marspot's own notice).
pub(super) fn answer_pane(f: &UserFrame) -> Option<String> {
    let env = envelope::parse(&f.content)?;
    let from = env.from.as_deref()?.strip_prefix("uds:")?;
    if !marspot_peer::panes::is_address(from) || env.from_plugin.as_deref() == Some(letter::RELAY_PLUGIN) {
        return None;
    }
    env.from_name.filter(|n| !n.is_empty())
}

/// marspot's own notice: asks for nothing, so its class is not weighed.
pub(super) fn is_notice(f: &UserFrame) -> bool {
    envelope::parse(&f.content).is_some_and(|e| {
        e.from_name.as_deref() == Some("marspot") && e.from.as_deref().is_some_and(|a| a.ends_with(&format!("/{}", letter::NOTICE_SENDER)))
    })
}

impl Worker {
    /// The address of pane `sid`, while the message process serves it.
    pub(super) fn pane_address(&self, sid: u64) -> Option<String> {
        self.pane_table.iter().find(|p| p.sid == Some(sid)).and_then(|p| p.address.as_ref()).map(|a| format!("uds:{a}"))
    }

    fn report(&self, sid: u64, mut req: Value) {
        if self.pane_address(sid).is_none() {
            return;
        }
        req.set("op", Value::from("report"));
        if report::send(&mail_proc::dir(), &req.to_json()).is_none() {
            lx_info!("peerbus.mail.report_left", "the message process did not answer; the report waits in its outbox", sid = sid);
        }
    }

    /// The session a message was handed to is named by its inbox, as the
    /// pane table names it: a new inbox is a new session.
    pub(super) fn report_handed(&self, sid: u64, id: &str, inbox: &str) {
        self.report(sid, obj([("input", "hand_ok".into()), ("id", id.into()), ("session", inbox.into())]));
    }

    pub(super) fn codex_hand_failed(&self, sid: u64, id: &str, reason: &str) {
        self.report(sid, obj([("input", "hand_failed".into()), ("id", id.into()), ("reason", reason.replace('\n', " ").into())]));
    }

    pub(super) fn codex_turn_started(&self, sid: u64, turn: &str, ids: &[String]) {
        let Some(pane) = self.pane_address(sid) else { return };
        let ids = Value::Arr(ids.iter().map(|i| i.as_str().into()).collect());
        self.report(sid, obj([("input", "turn_started".into()), ("pane", pane.into()), ("turn", turn.into()), ("ids", ids)]));
    }

    pub(super) fn codex_turn_ended(&self, sid: u64, turn: &str, text: Option<String>) {
        let Some(pane) = self.pane_address(sid) else { return };
        let mut req = obj([("input", "turn_ended".into()), ("pane", pane.into()), ("turn", turn.into())]);
        if let Some(t) = text {
            req.set("text", t.into());
        }
        self.who(sid, &mut req);
        self.report(sid, req);
    }

    /// Who an answer relayed for pane `sid` goes out as; the session is
    /// told once it reached the asker.
    fn who(&self, sid: u64, req: &mut Value) {
        let name = self.pane_table.iter().find(|p| p.sid == Some(sid)).map(|p| p.target().full_name());
        if let (Some(name), Some(b)) = (name, self.bindings.get(&sid)) {
            req.set("name", name.into());
            req.set("mode", b.class.as_str().into());
            req.set("tell", true.into());
        }
    }

    /// Read back what each followed thread did with its open messages
    /// while nobody listened; once per thread each time it is followed
    /// again, or a new message process took over.
    pub(super) fn reconcile_codex(&mut self) {
        let now_gen = super::mail_client::generation();
        if self.mail_gen != now_gen {
            self.mail_gen = now_gen;
            self.bindings.values_mut().for_each(|b| b.reconciled = false);
        }
        let due: Vec<u64> = self.bindings.iter().filter(|(_, b)| b.subscribed && !b.reconciled).map(|(s, _)| *s).collect();
        if due.is_empty() {
            return;
        }
        let Ok(open) = report::ask(&mail_proc::dir(), r#"{"op":"open"}"#) else { return };
        for sid in due {
            if let Some(b) = self.bindings.get_mut(&sid) {
                b.reconciled = true;
            }
            let Some(pane) = self.pane_address(sid) else { continue };
            let mine: Vec<Value> = open.get("open").map_or(&[][..], Value::arr).iter().filter(|m| m.str_at("to") == Some(pane.as_str())).cloned().collect();
            if !mine.is_empty() {
                self.read_back(sid, &pane, &mine);
            }
        }
    }

    fn read_back(&mut self, sid: u64, pane: &str, open: &[Value]) {
        let Some(b) = self.bindings.get(&sid) else { return };
        let (home, thread, inbox) = (b.home.clone(), b.thread.clone(), b.inbox.path.to_string_lossy().into_owned());
        let read = self.call(&home, "thread/read", obj([("threadId", thread.as_str().into()), ("includeTurns", true.into())]));
        let turns: Vec<Value> = read.ok().and_then(|r| r.at(&["thread", "turns"]).map(|t| t.arr().to_vec())).unwrap_or_default();
        let mut queued: Option<Vec<String>> = None;
        let now = marspot_peer::mail::daemon::now_ms();
        for m in open {
            let Some(id) = m.str_at("id") else { continue };
            if let Some(t) = turns.iter().find(|t| client_ids(t).iter().any(|c| c == id)) {
                let Some(turn) = t.str_at("id") else { continue };
                let ended = !matches!(t.str_at("status"), Some("inProgress") | None);
                lx_info!("peerbus.mail.read_back", "a turn took up an open message while nobody listened", sid = sid, ended = ended);
                let mut req = obj([("input", "thread_read".into()), ("pane", pane.into()), ("turn", turn.into()), ("ids", Value::Arr(vec![id.into()])), ("ended", ended.into())]);
                if let Some(text) = text_of(t).filter(|_| ended) {
                    req.set("text", text.into());
                }
                self.who(sid, &mut req);
                self.report(sid, req);
                continue;
            }
            if m.str_at("phase") == Some("started") && m.str_at("session").is_some_and(|s| s != inbox) && m.get("owes").and_then(Value::bool) == Some(true) {
                // the session that took it up is gone from the pane and
                // this one never had it: it is handed to this one
                self.report(sid, obj([("input", "lookup".into()), ("id", id.into()), ("found", false.into()), ("session", inbox.as_str().into())]));
                continue;
            }
            let settled = m.get("attempt_at").and_then(Value::i64).is_some_and(|at| now - at > HAND_SETTLE_MS);
            if m.str_at("phase") != Some("accepted") || !m.get("attempt_open").and_then(Value::bool).unwrap_or(false) || !settled {
                continue;
            }
            let q = queued.get_or_insert_with(|| self.queued_ids(&home, &thread));
            let found = q.iter().any(|c| c == id);
            self.report(sid, obj([("input", "lookup".into()), ("id", id.into()), ("found", found.into()), ("session", inbox.as_str().into())]));
        }
    }

    /// The client ids of what waits in a thread's queue.
    fn queued_ids(&mut self, home: &std::path::Path, thread: &str) -> Vec<String> {
        let r = self.call(home, "thread/queue/list", obj([("threadId", thread.into())]));
        // the page's one list, whatever the build calls it
        let data = match r {
            Ok(Value::Obj(fields)) => fields.into_iter().find_map(|(_, x)| matches!(x, Value::Arr(_)).then(|| x.arr().to_vec())).unwrap_or_default(),
            _ => Vec::new(),
        };
        data.iter().filter_map(|q| q.str_at("clientUserMessageId").map(str::to_string)).collect()
    }
}
