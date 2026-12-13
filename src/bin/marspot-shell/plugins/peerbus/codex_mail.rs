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
use marspot_term::{lx_info, lx_warn};

use super::codex_turns::{client_ids, opened_ids, text_of};

#[path = "codex_fallback.rs"]
pub(super) mod codex_fallback;
use super::mail_proc;
use super::worker::{Binding, Worker};

#[path = "mail_turn_pages.rs"]
mod turn_pages;

/// How long a hand-over may be under way before the shell, reading
/// back, takes a message neither queued nor in a turn as never handed.
/// One the message process opened before this image began was never this
/// image's to finish: it is looked up at once.
const HAND_SETTLE_MS: i64 = 150_000;
/// After a thread could not be read: when to read it again, and how many
/// reads in a row are tried before it is left until it is followed anew
/// or a new message process takes over.
pub(super) const READ_AGAIN_MS: i64 = 15_000;
pub(super) const READ_TRIES: u8 = 5;
/// Pages of a thread's queue read at most.
const QUEUE_PAGES: usize = 64;

/// The pane to answer `f` at, named for the agent: its sender's pane,
/// when it came from one and is a question (not a relayed answer, not
/// marspot's own notice).
pub(super) fn answer_pane(f: &UserFrame) -> Option<String> {
    let env = envelope::parse(&f.content)?;
    let from = env.from.as_deref()?.strip_prefix("uds:")?;
    if env.from_plugin.as_deref() == Some(letter::RELAY_PLUGIN) || !super::deliver::expects_reply(f, &env) {
        return None;
    }
    if !marspot_peer::panes::is_address(from) {
        // sent from a session's own inbox, around the record
        return codex_fallback::asker_pane(f).map(|p| p.target().full_name());
    }
    env.from_name.filter(|n| !n.is_empty())
}

impl Worker {
    /// The address of pane `sid`, while the message process serves it.
    pub(super) fn pane_address(&self, sid: u64) -> Option<String> {
        self.pane_table.iter().find(|p| p.sid == Some(sid)).and_then(|p| p.address.as_ref()).map(|a| format!("uds:{a}"))
    }

    /// The message process's answer, None when it gave none.
    fn report(&self, sid: u64, mut req: Value) -> Option<Value> {
        self.pane_address(sid)?;
        req.set("op", Value::from("report"));
        let answer = report::send(&mail_proc::dir(), &req.to_json());
        if answer.is_none() {
            lx_info!("peerbus.mail.report_left", "the message process did not answer; the report waits in its outbox", sid = sid);
        }
        answer
    }

    /// The session a message was handed to is named by its inbox, as the
    /// pane table names it: a new inbox is a new session.  Whether the
    /// record has the message, or may have: only its explicit word that
    /// it does not (`known: false`), or a pane with no address, has the
    /// shell carry the answer outside the record (`codex_fallback`).  A
    /// report left in the outbox is read by the next message process,
    /// which may well have the message.
    pub(super) fn report_handed(&self, sid: u64, id: &str, inbox: &str) -> bool {
        if self.pane_address(sid).is_none() {
            return false;
        }
        let answer = self.report(sid, obj([("input", "hand_ok".into()), ("id", id.into()), ("session", inbox.into())]));
        answer.is_none_or(|v| v.get("known").and_then(Value::bool) != Some(false))
    }

    pub(super) fn codex_hand_failed(&self, sid: u64, id: &str, reason: &str) {
        self.report(sid, obj([("input", "hand_failed".into()), ("id", id.into()), ("reason", reason.replace('\n', " ").into())]));
    }

    /// A turn of a followed thread started, completed an item, or ended.
    pub(super) fn codex_turn_note(&mut self, home: &std::path::Path, method: &str, params: Option<&Value>, thread: Option<String>) {
        let Some(sid) = thread.and_then(|t| self.find(home, &t)) else { return };
        let Some(b) = self.bindings.get_mut(&sid) else { return };
        if method == "item/completed" {
            let (Some(turn), Some(item)) = (params.and_then(|p| p.str_at("turnId")), params.and_then(|p| p.get("item"))) else { return };
            b.turns.fallback.item(turn, item);
            b.turns.prompt(turn, item);
            if let Some((id, opened)) = b.turns.item(turn, item) {
                b.turns.fallback.started(&id, turn);
                crate::plugins::helpers::confirm_submission(sid, &b.thread, std::iter::once(id.clone()));
                self.codex_turn_started(sid, turn, std::slice::from_ref(&id), opened);
            }
            return;
        }
        let turn = params.and_then(|p| p.at(&["turn", "id"])).and_then(Value::str).map(str::to_string);
        let mut text = None;
        if method == "turn/completed" {
            let own = turn.as_deref().is_some_and(|t| b.turns.heard_end(t));
            b.turns.ends.completed(params.and_then(|p| p.get("turn")), crate::plugins::claudecode::rooms::unix_now(), own);
            text = turn.as_deref().and_then(|t| b.turns.completed(t));
        }
        b.active_turn = if method == "turn/started" { turn.clone() } else { None };
        match (method, turn) {
            ("turn/started", Some(t)) => self.codex_turn_started(sid, &t, &[], false),
            ("turn/completed", Some(t)) => {
                self.fallback_turn_ended(sid, &t, text.as_deref());
                self.codex_turn_ended(sid, &t, text);
            }
            _ => {}
        }
    }

    /// `opened`: the messages `ids` started the turn.
    pub(super) fn codex_turn_started(&self, sid: u64, turn: &str, ids: &[String], opened: bool) {
        let Some(pane) = self.pane_address(sid) else { return };
        let ids = Value::Arr(ids.iter().map(|i| i.as_str().into()).collect());
        let mut req = obj([("input", "turn_started".into()), ("pane", pane.into()), ("turn", turn.into())]);
        if opened {
            req.set("opened", ids.clone());
        }
        req.set("ids", ids);
        self.report(sid, req);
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
            self.bindings.values_mut().for_each(|b| {
                b.reconciled = false;
                b.read_fails = 0;
                b.queue_fails = 0;
            });
        }
        let now = marspot_peer::mail::daemon::now_ms();
        let again = |b: &Binding| b.recheck_at.is_some_and(|t| now >= t);
        let due: Vec<u64> = self.bindings.iter().filter(|(_, b)| b.subscribed && (!b.reconciled || again(b))).map(|(s, _)| *s).collect();
        if due.is_empty() {
            return;
        }
        let Ok(open) = report::ask(&mail_proc::dir(), r#"{"op":"open"}"#) else {
            lx_info!("peerbus.mail.reconcile_unasked", "the message process gave no open list", due = due.len());
            return;
        };
        for sid in due {
            self.take_ends();
            self.releases_due(std::time::Instant::now());
            if self.moving(sid) { continue; }
            if let Some(b) = self.bindings.get_mut(&sid) {
                b.reconciled = true;
                b.recheck_at = None;
            }
            let Some(pane) = self.pane_address(sid) else {
                lx_info!("peerbus.mail.reconcile_no_address", "a due codex pane has no address yet", sid = sid);
                if let Some(b) = self.bindings.get_mut(&sid) {
                    b.recheck_at = Some(now + READ_AGAIN_MS);
                }
                continue;
            };
            let mut recheck = self.read_back_owed(sid, now);
            let all = open.get("open").map_or(&[][..], Value::arr);
            let mine: Vec<Value> = all.iter().filter(|m| m.str_at("to") == Some(pane.as_str())).cloned().collect();
            lx_info!("peerbus.mail.reconcile", "open messages looked at for a codex pane", sid = sid, pane = pane.as_str(), open = all.len(), mine = mine.len());
            if !mine.is_empty() {
                let mail = self.read_back(sid, &pane, &mine, now);
                recheck = match (recheck, mail) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                };
            }
            if let Some(b) = self.bindings.get_mut(&sid) {
                b.recheck_at = recheck;
            }
        }
    }

    /// When to read this thread back again, if a message is still to be
    /// looked at then.
    fn read_back(&mut self, sid: u64, pane: &str, open: &[Value], now: i64) -> Option<i64> {
        let b = self.bindings.get(&sid)?;
        let (home, thread, inbox) = (b.home.clone(), b.thread.clone(), b.inbox.path.to_string_lossy().into_owned());
        let born = self.born_ms;
        // the queue is read before the thread: an item that leaves the
        // queue for its turn in between is then in the turn the thread
        // read shows; read after, it would be in neither and handed over
        // a second time
        let queued = (!b.queue_unserved && open.iter().any(|m| cut_short(m, born, now))).then(|| self.queue_pass(sid, &home, &thread));
        let read = self.turns_with_mail(sid, &home, &thread, open, &[], usize::MAX);
        // a thread that could not be read says nothing of its turns: taken
        // for one without any, a message a turn took up would be handed
        // over again
        let Ok(turns) = read else {
            let b = self.bindings.get_mut(&sid)?;
            b.read_fails = b.read_fails.saturating_add(1);
            lx_warn!("peerbus.mail.read_back_failed", "a followed thread could not be read back", sid = sid, tries = b.read_fails);
            if b.read_fails < READ_TRIES {
                return Some(now + READ_AGAIN_MS);
            }
            // the open messages are left to the message process's limits,
            // which fail them and tell both panes
            let ids = open.iter().filter_map(|m| m.str_at("id")).collect::<Vec<_>>().join(",");
            lx_warn!("peerbus.mail.read_back_given_up", "a followed thread is not read back again until it is followed anew", sid = sid, tries = b.read_fails, ids = ids.as_str());
            return None;
        };
        if let Some(b) = self.bindings.get_mut(&sid) {
            b.read_fails = 0;
        }
        let mut recheck: Option<i64> = None;
        for m in open {
            let Some(id) = m.str_at("id") else { continue };
            if let Some(t) = turns.iter().find(|t| client_ids(t).iter().any(|c| c == id)) {
                let Some(turn) = t.str_at("id") else { continue };
                let ended = !matches!(t.str_at("status"), Some("inProgress") | None);
                lx_info!("peerbus.mail.read_back", "a turn took up an open message while nobody listened", sid = sid, ended = ended);
                let mut req = obj([("input", "thread_read".into()), ("pane", pane.into()), ("turn", turn.into()), ("ids", Value::Arr(vec![id.into()])), ("ended", ended.into())]);
                if opened_ids(t).iter().any(|c| c == id) {
                    req.set("opened", Value::Arr(vec![id.into()]));
                }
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
                self.handed_before(sid, id);
                self.report(sid, obj([("input", "lookup".into()), ("id", id.into()), ("found", false.into()), ("session", inbox.as_str().into())]));
                continue;
            }
            if !open_attempt(m) {
                continue;
            }
            let at = m.get("attempt_at").and_then(Value::i64).unwrap_or(now);
            if !cut_short(m, born, now) {
                lx_info!("peerbus.mail.read_back_settle", "an open hand-over of this image is left to settle", sid = sid, id = id, at = at, born = born);
                // this image may still be handing it over
                recheck = Some(recheck.map_or(at + HAND_SETTLE_MS + 1, |r| r.min(at + HAND_SETTLE_MS + 1)));
                continue;
            }
            // a queue that could not be read says nothing: a lookup on
            // it would hand the message over a second time.  Given up on,
            // the message is left to fail at the message process's limit,
            // which tells both panes
            let q = match &queued {
                Some(Ok(q)) => q,
                Some(Err(QueueUnread::Failed)) => {
                    if self.bindings.get(&sid).is_some_and(|b| b.queue_fails < READ_TRIES) {
                        recheck = Some(recheck.map_or(now + READ_AGAIN_MS, |r| r.min(now + READ_AGAIN_MS)));
                    }
                    continue;
                }
                Some(Err(QueueUnread::NotServed)) | None => continue,
            };
            let found = q.iter().any(|c| c == id);
            lx_info!("peerbus.mail.read_back_lookup", "an open hand-over from before this image is looked up", sid = sid, id = id, found = found, queued = q.len(), at = at, born = born);
            if !found {
                // the message process hands it over again on this answer
                self.handed_before(sid, id);
            }
            self.report(sid, obj([("input", "lookup".into()), ("id", id.into()), ("found", found.into()), ("session", inbox.as_str().into())]));
        }
        recheck
    }

    /// Message `id`, which an image before this one began handing to
    /// pane `sid`, is not a new one for the pane's rate when it comes again.
    fn handed_before(&mut self, sid: u64, id: &str) {
        if let Some(b) = self.bindings.get_mut(&sid) {
            b.rate.handed_before(id);
        }
    }

    /// One read of a thread's queue for a read-back pass, counted once
    /// however many messages wait on it.
    fn queue_pass(&mut self, sid: u64, home: &std::path::Path, thread: &str) -> Result<Vec<String>, QueueUnread> {
        let got = self.queued_ids(home, thread);
        let b = self.bindings.get_mut(&sid);
        match (&got, b) {
            (Ok(_), Some(b)) => b.queue_fails = 0,
            (Err(QueueUnread::Failed), Some(b)) => {
                b.queue_fails = b.queue_fails.saturating_add(1);
                lx_warn!("peerbus.mail.read_back_unqueued", "the thread's queue could not be read", sid = sid, tries = b.queue_fails);
            }
            (Err(QueueUnread::NotServed), Some(b)) => {
                b.queue_unserved = true;
                lx_warn!("peerbus.mail.queue_not_served", "queue not served by this app-server: a hand-over cut short cannot be looked up (codex 0.148.0 or newer serves it)", sid = sid);
            }
            (_, None) => {}
        }
        got
    }

    /// The client ids of what waits in a thread's queue, every page of
    /// it, or why it could not be read.
    pub(super) fn queued_ids(&mut self, home: &std::path::Path, thread: &str) -> Result<Vec<String>, QueueUnread> {
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        // a thread's queue is short; the bound stops a cursor that never ends
        for _ in 0..QUEUE_PAGES {
            let mut p = obj([("threadId", thread.into())]);
            if let Some(c) = &cursor {
                p.set("cursor", c.as_str().into());
            }
            let page = self.call(home, "thread/queue/list", p).map_err(|e| QueueUnread::of(&e))?;
            // the page's one list, whatever the build calls it
            let Value::Obj(fields) = &page else { return Err(QueueUnread::Failed) };
            let data = fields.iter().find_map(|(_, x)| matches!(x, Value::Arr(_)).then(|| x.arr())).unwrap_or_default();
            out.extend(data.iter().filter_map(|q| q.str_at("clientUserMessageId").map(str::to_string)));
            cursor = page.str_at("nextCursor").map(str::to_string);
            if cursor.is_none() {
                return Ok(out);
            }
        }
        Err(QueueUnread::Failed)
    }
}

/// An accepted message whose hand-over was begun and never reported.
fn open_attempt(m: &Value) -> bool {
    m.str_at("phase") == Some("accepted") && m.get("attempt_open").and_then(Value::bool).unwrap_or(false)
}

/// An open hand-over this image did not begin, or began long enough ago
/// that it will not finish now.
fn cut_short(m: &Value, born: i64, now: i64) -> bool {
    let at = m.get("attempt_at").and_then(Value::i64).unwrap_or(now);
    open_attempt(m) && !(at >= born && now - at <= HAND_SETTLE_MS)
}

/// Why a thread's queue could not be read.
#[derive(Debug, PartialEq)]
pub(super) enum QueueUnread {
    /// The app-server has no such method: a build from before codex
    /// 0.148.0, which will not gain it by asking again.
    NotServed,
    Failed,
}

impl QueueUnread {
    fn of(e: &marspot_peer::rpc::RpcError) -> QueueUnread {
        match e {
            // a request codex cannot parse names its method an unknown variant
            marspot_peer::rpc::RpcError::Remote { code, message } if *code == -32601 || message.contains("unknown variant") || message.contains("not served") => QueueUnread::NotServed,
            _ => QueueUnread::Failed,
        }
    }
}
