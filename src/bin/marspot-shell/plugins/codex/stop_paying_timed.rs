//! The credits rule's moves as timed restarts: an ordered move is told
//! to the session through its inbox, and `exec::NOTICE_S` later the
//! switch begins whatever the session is doing, a turn, sub-agents or
//! queued mail included; peerbus interrupts the running turn and the
//! sub-agents at work so the old home spends nothing more and can let
//! go of the thread.  A person typing in the pane at the deadline holds
//! it until five seconds after the last keystroke, at most a minute
//! more.  A notice the inbox never took (a pane with no inbox among
//! them) calls the move off at the deadline, and so does a pane no
//! longer on the account it was to leave, or under another codex, by a
//! person's switch inside the minute.  The rule's caps and cool-downs
//! are counted when the move is ordered, as before, and a move called
//! off gives its place back.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use marspot_proc::ProcId;
use marspot_agent::sched::level2::exec::{self, At, NOTICE_S, Watched, Would};

use super::stop_paying::{Log, Order, StopPaying};

/// Ordered moves waiting for their minute, at most.
const WAITING_CAP: usize = 32;

/// An ordered move, when its session was told, the codex it was told
/// to, and whether the inbox took the notice.
#[derive(Clone, Debug)]
pub(super) struct Waiting {
    pub order: Order,
    pub told_at: i64,
    pub codex: Option<ProcId>,
    pub delivered: Arc<AtomicBool>,
}

/// What became of a move whose minute is over.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Due {
    Go(Order, ProcId),
    Off(Order, &'static str),
}

impl StopPaying {
    /// `o` was ordered at `now` and its session, under `codex`, told:
    /// the move is made a minute later.
    pub(super) fn told(&mut self, o: Order, now: i64, codex: Option<ProcId>, delivered: Arc<AtomicBool>, log: &mut Log) {
        if self.waiting.len() >= WAITING_CAP {
            self.waiting.remove(0);
        }
        log.push(("quota.stop_paying.told", format!("sid={} from=P{} to=P{} in {NOTICE_S}s", o.sid, o.from, o.to)));
        self.waiting.push(Waiting { order: o, told_at: now, codex, delivered });
    }

    /// The moves whose minute is over at `now`, given each pane's last
    /// keystroke and the account and codex it is on now.
    pub(super) fn due(&mut self, now: i64, typed_at: impl Fn(u64) -> Option<i64>, on: impl Fn(u64) -> Option<(u8, ProcId)>) -> Vec<Due> {
        let mut out = Vec::new();
        self.waiting.retain(|w| {
            let watched = Watched { open_at: 0, dead_at: 0, exempt: true, clean_per_h: 0.0, long_background: false, lost_work: 0.0, gain: 0.0, noticed_at: Some(w.told_at) };
            if exec::decide(&watched, &At { at: now, typed_at: typed_at(w.order.sid) }) != Would::Switch {
                return true;
            }
            let o = w.order.clone();
            out.push(match (w.delivered.load(Ordering::Relaxed), w.codex, on(o.sid)) {
                (false, _, _) => Due::Off(o, "undelivered"),
                (true, Some(told), Some((profile, now_codex))) if profile == o.from && now_codex == told => Due::Go(o, told),
                _ => Due::Off(o, "moved_meanwhile"),
            });
            false
        });
        out
    }

    /// Forget the waiting moves of panes that are gone.
    pub(super) fn forget_waiting(&mut self, live: impl Fn(u64) -> bool) {
        self.waiting.retain(|w| live(w.order.sid));
        self.going.retain(|(o, _)| live(o.sid));
    }
}

/// Said to a codex session a minute before the credits rule moves it,
/// in the language marspot's other inbox messages use.
pub(super) fn notice_body(from: u8, to: u8) -> String {
    format!(
        "marspot：账号 P{from} 本周的额度已经用完，正在花付费额度，所以这个窗格将在 {NOTICE_S} 秒后切换到账号 P{to}。\
         若任务尚未完成，请在当前对话留下原任务、下一步及在运行的作业标识，供换号后接续。切换会打断正在进行的回合，并结束子代理。对话会在新账号上接着进行。到时窗格里会倒数 5 秒，人可以按 c 取消。这条消息不用回复。"
    )
}

/// Sends `body` to the codex at `codex_pid` through the inbox peerbus
/// relays to it; the flag is set once the inbox has it.
pub(super) fn tell(sid: u64, profile: u8, body: String, codex_pid: i32) -> Arc<AtomicBool> {
    let delivered = Arc::new(AtomicBool::new(false));
    let inbox = move || super::alloc_wire::inbox_of(codex_pid);
    crate::plugins::claudecode::heads_up::send_to(sid, profile, body, Arc::clone(&delivered), "quota.stop_paying.told", inbox);
    delivered
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: ProcId = ProcId { pid: 41, start_us: 1 };
    const B: ProcId = ProcId { pid: 42, start_us: 2 };

    fn order() -> Order {
        Order { sid: 9, from: 2, to: 1, before: None, plan_left_to: 0.5 }
    }

    fn told(delivered: bool) -> StopPaying {
        let mut s = StopPaying::default();
        s.told(order(), 100, Some(A), Arc::new(AtomicBool::new(delivered)), &mut Vec::new());
        s
    }

    #[test]
    fn stop_paying_timed_goes_only_on_a_delivered_notice_to_the_same_codex_on_the_same_account() {
        let none = |_| None;
        let mut s = told(true);
        assert!(s.due(100 + NOTICE_S - 1, none, |_| Some((2, A))).is_empty(), "inside the minute");
        assert_eq!(s.due(100 + NOTICE_S, none, |_| Some((2, A))), vec![Due::Go(order(), A)]);
        assert_eq!(told(false).due(100 + NOTICE_S, none, |_| Some((2, A))), vec![Due::Off(order(), "undelivered")]);
        // a person switched it inside the minute: to another account, or another codex
        assert_eq!(told(true).due(100 + NOTICE_S, none, |_| Some((1, B))), vec![Due::Off(order(), "moved_meanwhile")]);
        assert_eq!(told(true).due(100 + NOTICE_S, none, |_| Some((2, B))), vec![Due::Off(order(), "moved_meanwhile")]);
        assert_eq!(told(true).due(100 + NOTICE_S, none, |_| None), vec![Due::Off(order(), "moved_meanwhile")]);
        assert!(notice_body(2, 1).contains("60 秒"));
    }
}
