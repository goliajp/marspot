//! One pane address the message process listens on (`post`): a message
//! that arrives goes into the record (`submit`), which hands it to the
//! session the pane runs when it can, and keeps it while it cannot.
//! Any other frame (control, receipt) is for the session there now, or
//! nobody, which is logged.

use std::os::unix::net::UnixListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use crate::bounce;
use crate::envelope;
use crate::external;
use crate::frame::{self, Inbound};
use crate::panes::Pane;

use super::event::valid_id;
use super::letter;
use super::step::Submit;

const MAX_CONNS: usize = 8;
const IO_TIMEOUT: Duration = Duration::from_secs(30);

/// Puts a message into the record: its id, or why it was refused.
pub type Submitter = Arc<dyn Fn(Submit) -> Result<String, String> + Send + Sync>;

pub struct PaneBox {
    pub path: String,
    closing: AtomicBool,
    submit: Submitter,
}

impl PaneBox {
    pub fn new(path: String, submit: Submitter) -> PaneBox {
        PaneBox { path, closing: AtomicBool::new(false), submit }
    }

    pub fn accept(self: Arc<Self>, listener: UnixListener) {
        let active = Arc::new(AtomicUsize::new(0));
        let address = format!("uds:{}", self.path);
        for conn in marspot_term::exec_lock::incoming(&listener) {
            if self.closing.load(Ordering::SeqCst) {
                return;
            }
            let Ok(conn) = conn else { continue };
            if active.load(Ordering::SeqCst) >= MAX_CONNS {
                bounce::turn_away(conn, &address, |to, r| drop(crate::inbox::write(to, r)));
                continue;
            }
            active.fetch_add(1, Ordering::SeqCst);
            let (me, active) = (self.clone(), active.clone());
            let spawned = std::thread::Builder::new().name("mail-pane-conn".into()).spawn(move || {
                bounce::read_lines(conn, IO_TIMEOUT, |line| {
                    if !me.closing.load(Ordering::SeqCst) {
                        me.arrive(line.trim_end());
                    }
                });
                active.fetch_sub(1, Ordering::SeqCst);
            });
            if spawned.is_err() {
                continue;
            }
        }
    }

    fn arrive(&self, line: &str) {
        match frame::parse_line(line) {
            Ok(Inbound::User(_)) => {
                let line = match super::sender::from_pane(line, None) {
                    Ok(l) => l.unwrap_or_else(|| format!("{line}\n")),
                    Err(why) => return self.refuse(line, &why),
                };
                let Some(s) = submission(&line, &format!("uds:{}", self.path)) else { return };
                if let Err(why) = (self.submit)(s) {
                    self.refuse(&line, &why);
                }
            }
            // a receipt or notice for the session there now, like a control frame
            Ok(Inbound::Control { .. } | Inbound::Other) => {
                if let Err(e) = self.hand(line, &super::post::live_panes()) {
                    eprintln!("marspot-mail: a control frame for {} went nowhere: {e}", self.path);
                }
            }
            Ok(_) => {}
            Err(e) => eprintln!("marspot-mail: a bad frame for {}: {e}", self.path),
        }
    }

    /// Stop listening.
    pub fn close(&self) {
        self.closing.store(true, Ordering::SeqCst);
        let _ = marspot_term::uds_path::connect(&self.path);
        let _ = std::fs::remove_file(&self.path);
    }

    fn hand(&self, line: &str, live: &[Pane]) -> Result<(), String> {
        let p = live.iter().find(|p| p.address.as_deref() == Some(self.path.as_str()) && p.has_inbox()).ok_or("the pane runs no session now")?;
        crate::inbox::write(&p.socket, line)
    }

    fn refuse(&self, line: &str, why: &str) {
        if let Some((to, receipt)) = crate::relay::refusal(line, &format!("uds:{}", self.path), why) {
            let _ = crate::inbox::write(&to, &receipt);
        }
    }
}

/// The record's view of message frame `line` for the pane at `to`: who
/// sent it (its pane's address, `external:NAME` for a sender outside
/// every session, else its own reply address), its id, what it says it
/// answers, and the frame itself as its text.
pub fn submission(line: &str, to: &str) -> Option<Submit> {
    let Ok(Inbound::User(f)) = frame::parse_line(line.trim_end()) else { return None };
    let env = envelope::parse(&f.content);
    let name = env.as_ref().and_then(|e| e.from_name.clone());
    let from = match (&name, &f.from) {
        (Some(n), _) if external::starts_external(n) => format!("external:{}", &n["external:".len()..]),
        (_, Some(a)) => a.clone(),
        _ => "external:unknown".to_string(),
    };
    let (in_reply_to, expect_reply) = env.as_ref().map_or((None, true), |e| letter::marks(&e.body));
    let expect_reply = expect_reply && f.expect_reply;
    let id = f.msg_id.clone().filter(|i| valid_id(i)).unwrap_or_else(crate::rand::uuid_v4);
    let body = letter::stamped(line, &id, None, expect_reply)?;
    Some(Submit { id, from, to: to.to_string(), body, in_reply_to, expect_reply, name, refuse: None })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::envelope::{Header, Mode};
    use crate::frame::Priority;

    fn line(name: &str, body: &str, id: &str) -> String {
        let h = Header { from: "uds:/tmp/cc-socks/mp-abcdef-11.sock".into(), from_name: Some(name.into()), from_mode: Some(Mode::Bypass) };
        frame::user_line(&envelope::encode(&h, body), "uds:/tmp/cc-socks/mp-abcdef-11.sock", Priority::Next, id)
    }

    #[test]
    fn a_message_becomes_a_submission_from_its_pane() {
        let s = submission(&line("asker#11", "marspot-in-reply-to: q-9\nyes", "m-1"), "uds:/tmp/cc-socks/mp-abcdef-22.sock").unwrap();
        assert_eq!((s.id.as_str(), s.from.as_str(), s.in_reply_to.as_deref(), s.expect_reply), ("m-1", "uds:/tmp/cc-socks/mp-abcdef-11.sock", Some("q-9"), true));
        assert_eq!(s.name.as_deref(), Some("asker#11"));
        let outside = submission(&line("external:cron", "report", "m-2"), "uds:/x.sock").unwrap();
        assert_eq!(outside.from, "external:cron", "an outside sender is owed nothing");
        let fresh = submission(&line("a", "hi", "../bad"), "uds:/x.sock").unwrap();
        assert!(valid_id(&fresh.id) && fresh.body.contains(&fresh.id), "a usable id is given and carried");
        assert!(submission(r#"{"type":"control","action":"x"}"#, "uds:/x.sock").is_none());
    }
}
