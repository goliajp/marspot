//! What happens to a frame that reached a Codex inbox: whether it is
//! let in, what text Codex is given, and the receipt the sender gets.

use std::collections::VecDeque;
use std::path::Path;
use std::time::{Duration, Instant};

use marspot_peer::envelope;
use marspot_peer::frame::{self, DropReason, Receipt, UserFrame};
use marspot_term::lx_info;

/// Messages one Codex session accepts per minute.
pub(super) const RATE_PER_MIN: usize = 30;
/// Longest relay chain accepted.
const MAX_HOPS: usize = 8;

/// Why a frame was not let in, worded for the sender's model.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Refusal {
    /// Not wrapped as a message from another session: given to the
    /// agent bare it would read as its user's own words.
    NoEnvelope,
    RateLimited,
    TooManyHops,
}

impl Refusal {
    /// The receipt the sender gets.
    pub fn receipt(&self) -> Receipt {
        match self {
            Refusal::NoEnvelope => Receipt::Refused,
            Refusal::RateLimited => Receipt::Dropped(DropReason::RateLimited),
            Refusal::TooManyHops => Receipt::Dropped(DropReason::HopRunaway),
        }
    }

    pub fn reason(&self) -> String {
        match self {
            Refusal::NoEnvelope => "not a cross-session message".into(),
            Refusal::RateLimited => format!("recipient accepts at most {RATE_PER_MIN} messages a minute"),
            Refusal::TooManyHops => format!("relayed through more than {MAX_HOPS} sessions"),
        }
    }
}

/// Ids remembered as handed over by an image before this one.
const KEEP: usize = 128;

/// Sliding one-minute window over the new messages let in.  A message
/// handed over again (after an update cut its hand-over short, or after
/// the session turned it away and the message process tries again) is
/// what its sender sent once: it is let in and not counted.
#[derive(Default)]
pub(super) struct Rate {
    recent: VecDeque<(Instant, Option<String>)>,
    before: VecDeque<String>,
}

impl Rate {
    /// Message `id` was handed over to this pane before, by an image
    /// before this one: when it comes again it is not new.
    pub fn handed_before(&mut self, id: &str) {
        if self.before.iter().any(|b| b == id) {
            return;
        }
        if self.before.len() == KEEP {
            self.before.pop_front();
        }
        self.before.push_back(id.to_string());
    }

    pub fn admit(&mut self, now: Instant, id: Option<&str>) -> bool {
        while self.recent.front().is_some_and(|(t, _)| now.duration_since(*t) >= Duration::from_secs(60)) {
            self.recent.pop_front();
        }
        if let Some(id) = id
            && (self.before.iter().any(|b| b == id) || self.recent.iter().any(|(_, r)| r.as_deref() == Some(id)))
        {
            return true;
        }
        if self.recent.len() >= RATE_PER_MIN {
            return false;
        }
        self.recent.push_back((now, id.map(str::to_string)));
        true
    }
}

/// A frame that passed the checks, ready for Codex.
#[derive(Debug, PartialEq)]
pub(super) struct Admitted {
    pub text: String,
    expect_reply: bool,
    /// Where the receipt goes, when the sender gave a usable address.
    pub reply_to: Option<String>,
}

/// The sender's reply address: the envelope's, else the frame's.
pub(super) fn reply_address(f: &UserFrame) -> Option<String> {
    envelope::parse(&f.content)
        .and_then(|e| e.from)
        .or_else(|| f.from.clone())
        .filter(|a| a.starts_with("uds:") && envelope::is_address(a))
}

/// Sessions of every permission class message each other: a message
/// whose sender runs in another class than the recipient, or states
/// none, is let in all the same.  The envelope goes on as it came, with
/// the class the sender stated and no other.
pub(super) fn admit(f: &UserFrame, rate: &mut Rate, now: Instant) -> Result<Admitted, Refusal> {
    let Some(env) = envelope::parse(&f.content) else {
        return Err(Refusal::NoEnvelope);
    };
    if env.hop_chain.as_ref().is_some_and(|h| h.len() > MAX_HOPS) {
        return Err(Refusal::TooManyHops);
    }
    if !rate.admit(now, f.msg_id.as_deref()) {
        return Err(Refusal::RateLimited);
    }
    let reply_to = reply_address(f);
    // The envelope goes to Codex as it came, exactly what a Claude
    // session is shown: who it is from and where to answer.  How to
    // answer is in the SendMessage tool's description, as in Claude.
    Ok(Admitted { text: f.content.clone(), reply_to, expect_reply: expects_reply(f, &env) })
}

pub(super) fn expects_reply(f: &UserFrame, env: &envelope::Parsed) -> bool {
    f.expect_reply && marspot_peer::mail::letter::marks(&env.body).1
}

/// What the agent is given for an admitted message: the envelope, and
/// for a question from a session in a pane, the pane's full name to
/// answer to.  A socket address dies with the session that asked; the
/// pane's name reaches whichever session is in that pane by the time
/// the answer is ready.
pub(super) fn question_text(admitted: Admitted, pane: Option<&str>) -> String {
    let Admitted { text, expect_reply, .. } = admitted;
    if !expect_reply {
        return format!("{text}\n\n[marspot] No reply requested. Do not send an acknowledgement.");
    }
    match pane {
        Some(pane) => format!(
            "{text}\n\n[marspot] Answer this with the SendMessage tool, to=\"{pane}\": that is the asking session's pane, which reaches whatever session is in it when you send. The tool's result says whether it arrived."
        ),
        None => text,
    }
}

/// Tell a sender what happened.  Best effort: a sender that has gone
/// away has nobody left to tell.
pub(super) fn send_receipt(relay: &Path, to: &str, from: &str, r: Receipt, orig_msg_id: Option<&str>, reason: &str) {
    if let Err(e) = send_line(relay, to, &frame::receipt_line(r, from, orig_msg_id, reason)) {
        lx_info!("peerbus.receipt_failed", &e, to = to.to_string());
    }
}

/// One frame to a `uds:` address, through the session's relay.  The
/// caller decides what a failure means: only it knows whether anyone
/// relies on the frame arriving.
pub(super) fn send_line(relay: &Path, to: &str, line: &str) -> Result<(), String> {
    let path = to.strip_prefix("uds:").ok_or_else(|| format!("not a uds address: {to}"))?;
    marspot_peer::relay::send_via(&relay.to_string_lossy(), path, line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use marspot_peer::envelope::{Header, Mode};
    use marspot_peer::frame::Priority;
    use marspot_peer::json;

    fn frame_from(mode: Option<Mode>, body: &str) -> UserFrame {
        let h = Header { from: "uds:/tmp/cc-socks/9.sock".into(), from_name: Some("luna-37".into()), from_mode: mode };
        UserFrame { expect_reply: true, content: envelope::encode(&h, body), from: Some("uds:/tmp/cc-socks/9.sock".into()), priority: Priority::Next, msg_id: Some("m".into()) }
    }

    #[test]
    fn a_message_is_admitted_as_the_envelope_alone() {
        let f = frame_from(Some(Mode::Bypass), "do the thing");
        let a = admit(&f, &mut Rate::default(), Instant::now()).unwrap();
        assert_eq!(a.text, f.content, "what a Claude session would be shown");
        assert_eq!(a.reply_to.as_deref(), Some("uds:/tmp/cc-socks/9.sock"));
    }

    /// The recipient's class is not asked: whatever the sender stated,
    /// or nothing, the message goes in with the envelope it came with.
    #[test]
    fn every_class_or_none_is_admitted_as_it_was_stated() {
        let mut rate = Rate::default();
        for m in [None, Some(Mode::Prompting), Some(Mode::Bypass)] {
            let f = frame_from(m, "x");
            let a = admit(&f, &mut rate, Instant::now()).unwrap();
            assert_eq!(a.text, f.content);
            assert_eq!(envelope::parse(&a.text).and_then(|e| e.from_mode), m, "the class the sender stated, and no other");
        }
        let plain = UserFrame { expect_reply: true, content: "no envelope".into(), from: None, priority: Priority::Next, msg_id: None };
        assert_eq!(admit(&plain, &mut rate, Instant::now()), Err(Refusal::NoEnvelope), "bare text would read as the user's own");
        // marspot's own notice states no class
        let notice = json::parse(&crate::plugins::claudecode::heads_up::frame_line("/tmp/cc-socks/9.sock", "x")).unwrap();
        let f = UserFrame { expect_reply: true, content: notice.at(&["message", "content"]).and_then(json::Value::str).unwrap().into(), from: None, priority: Priority::Next, msg_id: None };
        assert_eq!(envelope::parse(&admit(&f, &mut rate, Instant::now()).unwrap().text).and_then(|e| e.from_mode), None);
        let mut full = Rate::default();
        while full.admit(Instant::now(), None) {}
        assert_eq!(admit(&frame_from(Some(Mode::Prompting), "x"), &mut full, Instant::now()), Err(Refusal::RateLimited));
    }

    /// Only statuses and drop reasons a Claude Code sender understands.
    #[test]
    fn refusals_map_to_claude_receipts() {
        assert_eq!(Refusal::NoEnvelope.receipt(), Receipt::Refused);
        assert_eq!(Refusal::RateLimited.receipt(), Receipt::Dropped(DropReason::RateLimited));
        assert_eq!(Refusal::TooManyHops.receipt(), Receipt::Dropped(DropReason::HopRunaway));
    }

    #[test]
    fn the_rate_window_slides() {
        let mut rate = Rate::default();
        let t0 = Instant::now();
        for _ in 0..RATE_PER_MIN {
            assert!(rate.admit(t0, None));
        }
        assert!(!rate.admit(t0 + Duration::from_secs(59), None));
        assert!(rate.admit(t0 + Duration::from_secs(60), None));
    }

    /// A message handed over before, by this image or one before it, is
    /// let in without being counted; a new one is still turned away.
    #[test]
    fn a_message_handed_over_again_is_not_counted() {
        let mut rate = Rate::default();
        let t0 = Instant::now();
        rate.handed_before("old");
        for i in 0..RATE_PER_MIN {
            assert!(rate.admit(t0, Some(&format!("new-{i}"))));
        }
        assert!(rate.admit(t0, Some("old")), "handed over by an image before this one");
        assert!(rate.admit(t0, Some("new-3")), "let in a minute ago, handed over again");
        assert!(!rate.admit(t0, Some("new-x")), "a new message is turned away");
        assert!(!rate.admit(t0, None), "and one without an id");
    }

    /// The ids remembered as handed over before are bounded.
    #[test]
    fn the_ids_handed_over_before_are_bounded() {
        let mut rate = Rate::default();
        for i in 0..2 * KEEP {
            rate.handed_before(&format!("m{i}"));
        }
        rate.handed_before("m300");
        assert_eq!(rate.before.len(), KEEP);
        let t0 = Instant::now();
        while rate.admit(t0, None) {}
        assert!(!rate.admit(t0, Some("m0")), "the oldest went");
        assert!(rate.admit(t0, Some(&format!("m{}", 2 * KEEP - 1))));
    }

    #[test]
    fn long_relay_chains_are_refused() {
        let hop = "0123456789abcdef01234567";
        let chain = [hop; MAX_HOPS + 1].join(",");
        let content = format!("<cross-session-message from=\"uds:/a.sock\" hop-chain=\"{chain}\" from-mode=\"bypass\">\nb\n</cross-session-message>");
        let f = UserFrame { expect_reply: true, content, from: None, priority: Priority::Next, msg_id: None };
        assert_eq!(admit(&f, &mut Rate::default(), Instant::now()), Err(Refusal::TooManyHops));
    }

    #[test]
    fn stamped_mail_keeps_the_senders_reply_choice() {
        use marspot_peer::frame::{self, Inbound};
        use marspot_peer::mail::letter;
        let h = Header { from: "uds:/tmp/cc-socks/mp-efb2a5-5251.sock".into(), from_name: Some("marspot#5251".into()), from_mode: Some(Mode::Bypass) };
        for (body, asks) in [("ready?", true), ("quote:\nmarspot-expect-reply: no", true), ("marspot-expect-reply: no\ndone", false), ("marspot-in-reply-to: q-1\nmarspot-expect-reply: no\ndone", false)] {
            let line = frame::user_line(&envelope::encode(&h, body), &h.from, Priority::Next, "old");
            for note in [None, Some("held by marspot"), Some("the previous session stopped before reading it")] {
                let stamped = letter::stamped(&line, "new", note, true).unwrap();
                let Ok(Inbound::User(f)) = frame::parse_line(stamped.trim_end()) else { panic!("{stamped}") };
                let a = admit(&f, &mut Rate::default(), Instant::now()).unwrap();
                let pane = super::super::codex_mail::answer_pane(&f);
                let text = question_text(a, pane.as_deref());
                assert_eq!(text.contains("[marspot] Answer this"), asks, "{text}");
            }
        }
    }

    /// A message whose sender asked for no answer is not given the line
    /// that tells the agent to answer it.
    #[test]
    fn a_message_that_asks_no_reply_is_not_told_to_answer() {
        let from = "uds:/tmp/cc-socks/mp-efb2a5-9918.sock";
        let frame = |body: &str| {
            let h = Header { from: from.into(), from_name: Some("torajs#9918".into()), from_mode: Some(Mode::Bypass) };
            UserFrame { expect_reply: true, content: envelope::encode(&h, body), from: Some(from.into()), priority: Priority::Next, msg_id: Some("m".into()) }
        };
        let asks = frame("is it done?");
        assert_eq!(super::super::codex_mail::answer_pane(&asks).as_deref(), Some("torajs#9918"));
        let fyi = frame(&format!("{}\nit is done", marspot_peer::mail::letter::NO_REPLY));
        assert_eq!(super::super::codex_mail::answer_pane(&fyi), None);
        let text = question_text(admit(&fyi, &mut Rate::default(), Instant::now()).unwrap(), super::super::codex_mail::answer_pane(&fyi).as_deref());
        assert!(!text.contains("Answer this"), "{text}");
        assert_eq!(text, question_text(admit(&fyi, &mut Rate::default(), Instant::now()).unwrap(), Some("torajs#9918")));
        assert!(text.ends_with("Do not send an acknowledgement."));
    }
}
