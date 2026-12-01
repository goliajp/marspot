//! Where an answer goes when the agent did not send it, and what the
//! answering pane is told about it.
//!
//! A question names the asker's pane (`base#code`) for the answer: the
//! agent's own `SendMessage` to that name is the way an answer is meant
//! to travel, and its tool result says in the pane whether it arrived.
//! The turn's final answer is forwarded only when the turn sent nothing
//! to the asker.  It goes to the session in the asker's pane at that
//! moment, which is a later session when the one that asked has
//! restarted, and the answering session is told in its pane whether it
//! got there: an answer nobody received must not pass for sent.

use marspot_peer::frame::{self, Priority, UserFrame};
use marspot_peer::panes::Pane;
use marspot_peer::rand::uuid_v4;
use marspot_term::{lx_info, lx_warn};

use super::deliver;
use super::reply::{self, Asker};
use super::worker::Worker;

/// The pane the session at `reply_to` is in, when it is in a pane with
/// a code.
pub(super) fn pane_of(reply_to: &str) -> Option<Pane> {
    let path = reply_to.strip_prefix("uds:")?;
    let entries = marspot_peer::peers::live_entries();
    marspot_peer::panes::live(&entries).into_iter().find(|p| p.socket == path && p.code.is_some())
}

/// Who is owed an answer to `f`, sent from `reply_to`, and the pane
/// they asked from.
pub(super) fn asker(f: &UserFrame, reply_to: String) -> Option<Asker> {
    let a = reply::asker(&f.content, reply_to)?;
    let pane = pane_of(&a.reply_to);
    Some(Asker { pane: pane.as_ref().map(|p| p.target().full_name()), pane_sid: pane.and_then(|p| p.sid), msg_id: f.msg_id.clone(), ..a })
}

/// The asker's pane for `f`, when `f` is a question someone is owed an
/// answer to: not a forwarded answer, nor a message from outside every
/// session.
pub(super) fn question_pane(f: &UserFrame) -> Option<String> {
    let to = deliver::reply_address(f)?;
    reply::asker(&f.content, to.clone())?;
    pane_of(&to).map(|p| p.target().full_name())
}

/// Where the answer for `asker` goes now, and whether that is a later
/// session than the one that asked.  `Err` says why it goes nowhere:
/// the asker's pane has closed and its code is another pane's now.
fn target(asker: &Asker) -> Result<(String, bool), String> {
    let same = || Ok((asker.reply_to.clone(), false));
    let Some((full, code)) = asker.pane.as_deref().and_then(|p| Some((p, reply::code_of(p)?))) else { return same() };
    let entries = marspot_peer::peers::live_entries();
    let panes = marspot_peer::panes::live(&entries);
    match pick(&panes, code, asker.pane_sid) {
        Pick::Pane(p) => {
            let to = format!("uds:{}", p.socket);
            let later = to != asker.reply_to;
            Ok((to, later))
        }
        Pick::Reused(p) => Err(format!("{full} 已经关闭，它的编号 {code} 现在属于另一个窗格 {}", p.target().full_name())),
        Pick::None => same(),
    }
}

enum Pick<'a> {
    Pane(&'a Pane),
    Reused(&'a Pane),
    None,
}

/// The live pane with `code` that is the asker's pane: the one with its
/// id when ids are known on both sides.  A pane with the code and
/// another id is a new pane that got the code after the asker's closed.
fn pick(panes: &[Pane], code: u16, sid: Option<u64>) -> Pick<'_> {
    let coded = || panes.iter().filter(|p| p.code == Some(code) && p.has_inbox());
    if let Some(p) = coded().find(|p| p.sid.is_none() || sid.is_none() || p.sid == sid) {
        return Pick::Pane(p);
    }
    coded().next().map_or(Pick::None, Pick::Reused)
}

/// Whether a `SendMessage` to `to` went to `asker`'s own pane, as the
/// sending side resolves it now: a base name another pane shares is
/// refused there, and one the asker's pane no longer has reaches
/// another pane.
pub(super) fn reaches(asker: &Asker, to: &str) -> bool {
    let Some(code) = asker.pane.as_deref().and_then(reply::code_of) else { return false };
    let entries = marspot_peer::peers::live_entries();
    let panes = marspot_peer::panes::live(&entries);
    let Ok(r) = marspot_peer::peers::resolve(&entries, &panes, to) else { return false };
    panes.iter().any(|p| p.socket == r.socket && p.code == Some(code) && (p.sid.is_none() || asker.pane_sid.is_none() || p.sid == asker.pane_sid))
}

/// What the answering session is shown once the answer went to `label`.
pub(super) fn delivered_text(label: &str, later: bool) -> String {
    let who = if later { format!("{label} 里现在的会话（提问的会话已经结束）") } else { label.to_string() };
    format!("marspot：你这一回合的回答已自动送到 {who}。这条消息不用回复")
}

/// What the answering session is shown when the answer reached nobody.
pub(super) fn undelivered_text(label: &str, why: &str) -> String {
    format!(
        "marspot：你这一回合对 {label} 的回答没送到：{why}。对方没有收到。如果还需要，请用 SendMessage 自己发给 {label}，或者告诉用户"
    )
}

impl Worker {
    /// Forward each owed answer of the session in pane `sid`, and tell
    /// that session what became of it.
    pub(super) fn relay_owed(&mut self, sid: u64, owed: Vec<(Asker, String)>) {
        let Some(b) = self.bindings.get(&sid) else { return };
        let from = format!("uds:{}", b.inbox.path.display());
        let header = reply::relay_header(from.clone(), &b.record.name, b.class);
        let (relay, home, thread) = (b.inbox.relay.clone(), b.home.clone(), b.thread.clone());
        for (asker, answer) in owed {
            let sent = target(&asker).and_then(|(to, later)| {
                let content = if later { reply::envelope_with(&header, &reply::body_for_successor(&asker, &answer)) } else { reply::envelope(&header, &answer) };
                let line = frame::user_line(&content, &from, Priority::Next, &uuid_v4());
                deliver::send_line(&relay, &to, &line).map(|()| (to.clone(), later)).map_err(|e| format!("{e} ({to})"))
            });
            let told = match sent {
                Ok((to, later)) => {
                    let whom = if later { "the asker's pane's later session" } else { "the asker" };
                    lx_info!("peerbus.answer_relayed", &format!("the turn's answer went to {whom}"), sid = sid, to = to);
                    delivered_text(asker.label(), later)
                }
                Err(e) => {
                    lx_warn!("peerbus.answer_undelivered", &e, sid = sid, asker = asker.reply_to);
                    undelivered_text(asker.label(), &e)
                }
            };
            let (result, via) = self.hand_over(&home, &thread, told, None, uuid_v4());
            match result {
                Ok(_) => lx_info!("peerbus.answer_outcome_told", "the answering session was told", sid = sid, via = via),
                Err(e) => lx_warn!("peerbus.answer_outcome_untold", &e.to_string(), sid = sid, via = via),
            }
        }
    }
}
