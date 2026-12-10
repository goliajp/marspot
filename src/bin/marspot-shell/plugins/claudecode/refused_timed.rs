//! A refused pane moves as a planned switch does: once a move is chosen
//! the session is told, through its inbox, that it moves in
//! `exec::NOTICE_S`, and that long after it is moved, whatever runs in
//! it.  A command in the foreground or work in the background no longer
//! holds it; what they lose is the accepted cost.  The one guard is a
//! person typing in the pane at the deadline (`exec::decide`).  The target
//! told stays the target until the switch is made unless it stops
//! answering; then the new one is told, once.  A notice the inbox
//! never took calls the move off at its deadline, and no other notice
//! goes out for `RETRY_S`; a session told of a move that is not coming
//! (its target stops answering and the choice made now is to hold, or
//! its account answers again) is told to carry on.  A switch that fails
//! to start is tried once more on the next pass, and then called off
//! with a word to carry on, and no other notice goes out for `RETRY_S`
//! either: a start that keeps failing is told every few minutes, not on
//! every pass after its minute.  A
//! pane the planner's executor already told of a switch, delivered or on
//! its way, moves by that notice (`steer`), or is told of the new target
//! once when the old one stopped answering.
//!
//! Every moved session is told to carry on whether or not it was
//! working: a pane refused mid-turn looks idle afterwards, since the CLI
//! printed its error and closed the turn, and nothing in its transcript
//! tells "finished" from "cut off" (2026-09-30: three of six panes moved
//! in silence had lost a turn to the very refusal that moved them).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use marspot_agent::sched::level2::exec::{self, At, NOTICE_S, Watched, Would};

use super::super::allocation_exec::{refusal_told, say, take_over};
use super::super::quota::Move;
use super::super::bind_meta::{BindMeta, Stranding};
use super::super::{LogLevel, PluginHost, heads_up, rooms};

/// After a notice the inbox never took, or a switch that failed to start
/// twice, no other notice goes out this long.
const RETRY_S: i64 = 300;

/// What a refused pane's move does on this pass.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Go {
    /// It moves now.
    Now,
    /// Its notice runs: the move holds room on its target.
    Told,
    /// No move is under way (a notice the inbox never took, and the
    /// wait after it).
    Not,
}

/// Whether pane `sid`, refused on `from`, moves to `to` now, sending
/// its notice first if none was sent for `to`.
pub(super) fn go(host: &dyn PluginHost, tally: &mut Stranding, sid: u64, from: u8, to: u8, claude_pid: i32) -> Go {
    let now = rooms::unix_now();
    let typed_at = crate::plugins::cold_restore::hub_last_typed(sid);
    match decide(tally.told.filter(|t| t.0 == to).map(|t| t.1), now, typed_at) {
        Would::Notify if tally.called_off_at.is_some_and(|at| now - at < RETRY_S) => Go::Not,
        Would::Notify => {
            // a new notice, or a new target: its switch has not failed yet
            (tally.told, tally.switch_failed) = (Some((to, now)), 0);
            tally.delivered = Arc::new(AtomicBool::new(false));
            refusal_told(sid);
            host.log(LogLevel::Info, "quota.moving.told", &format!("sid={sid} P{from} → P{to} in {NOTICE_S}s"));
            heads_up::send_to(sid, from, notice_body(from, to), Arc::clone(&tally.delivered), "quota.moving.told", move || heads_up::inbox_of(claude_pid));
            Go::Told
        }
        Would::Wait => Go::Told,
        Would::Switch if !tally.delivered.load(Ordering::Relaxed) => {
            tally.told = None;
            tally.called_off_at = Some(now);
            host.log(LogLevel::Info, "quota.moving.cancelled", &format!("sid={sid} P{from} → P{to} why=undelivered told=0"));
            Go::Not
        }
        // the notice stays until the switch is made or called off
        Would::Switch => Go::Now,
    }
}

/// The move a refused pane makes on this pass, from `decision`, the
/// choice made now.  A notice of the planner's for the pane, delivered
/// or on its way, becomes this move's, so that the session hears of one
/// move only; `refused_at`: when its account refused it.  A move told
/// stays the move until it is made, whatever the choice says between,
/// unless its target is `gone`: a choice that flips between holding and
/// moving would otherwise tell the session to carry on and of a move
/// again every other pass, before the deadline or inside the typing
/// grace after it.  A taken-over notice whose target is gone gives way
/// to the choice made now: a new target is told once, a hold tells the
/// session to carry on.  `from`: the number the pane is on; `account`:
/// the same account as the planner names it.
pub(super) fn steer(host: &dyn PluginHost, tally: &mut Stranding, sid: u64, (from, account): (u8, u8), refused_at: Option<i64>, decision: Move, gone: impl Fn(u8) -> bool) -> Move {
    let now = rooms::unix_now();
    if tally.told.is_none()
        && let Some(t) = take_over(sid, account, |at| late_s(at, refused_at, now))
    {
        tally.told = Some((t.to, t.at));
        tally.delivered = t.delivered;
        let line = format!("sid={sid} P{from} → P{} account=P{account} late_s={} noticed_s={} gone={}", t.to, late_s(t.at, refused_at, now), now - t.at, u8::from(gone(t.to)));
        host.log(LogLevel::Info, "sched.switch.late_after_refusal", &line);
    }
    damped(tally.told, decision, gone)
}

/// How long after the refusal at `refused_at` the switch noticed at
/// `told_at` comes, seen at `now`.
pub(super) fn late_s(told_at: i64, refused_at: Option<i64>, now: i64) -> i64 {
    (told_at + NOTICE_S).max(now) - refused_at.unwrap_or(now).min(now)
}

/// `decision`, unless a move told runs toward a target that is not
/// gone: before its deadline and after it alike, until it is made.
pub(super) fn damped(told: Option<(u8, i64)>, decision: Move, gone: impl Fn(u8) -> bool) -> Move {
    match told {
        Some((to, _)) if !gone(to) => Move::To(to),
        _ => decision,
    }
}

/// The switch of a move told failed to start: tried once more on the
/// next pass, and then called off with a word to carry on; no other
/// notice goes out for `RETRY_S`.
pub(super) fn failed(host: &dyn PluginHost, tally: &mut Stranding, sid: u64, meta: &BindMeta) {
    tally.switch_failed += 1;
    if tally.switch_failed >= 2 {
        tally.switch_failed = 0;
        tally.called_off_at = Some(rooms::unix_now());
        call_off(host, tally, sid, meta, "switch_failed");
    }
}

/// The choice made now holds the pane, for `why`: a move told is called
/// off, and its failed starts are forgotten.
pub(super) fn held(host: &dyn PluginHost, tally: &mut Stranding, sid: u64, meta: &BindMeta, why: &str) {
    tally.switch_failed = 0;
    call_off(host, tally, sid, meta, why);
}

/// A session told of a move that is not coming any more, for `why`, is
/// told to carry on; one whose notice the inbox never took is not.
pub(in crate::plugins::claudecode) fn call_off(host: &dyn PluginHost, tally: &mut Stranding, sid: u64, meta: &BindMeta, why: &str) {
    let Some((to, _)) = tally.told.take() else { return };
    let heard = tally.delivered.load(Ordering::Relaxed);
    if heard {
        say::carry_on(sid, meta.claude.pid, meta.profile_num);
    }
    host.log(LogLevel::Info, "quota.moving.cancelled", &format!("sid={sid} P{} → P{to} why={why} told={}", meta.profile_num, u8::from(heard)));
}

/// A stranded pane whose account answers it again leaves the tally:
/// false, after telling it to carry on if it was told of a move, or to
/// go on if it waited there for the five-hour window.
pub(super) fn released(host: &dyn PluginHost, tally: &mut Stranding, sid: u64, meta: &BindMeta) -> bool {
    call_off(host, tally, sid, meta, "not_refused");
    if tally.hold_said == Some(super::refused_choice::FIVE_WAITS) {
        say::five_renewed(sid, meta.claude.pid, meta.profile_num);
        host.log(LogLevel::Info, "quota.five.renewed", &format!("sid={sid} P{} answers again", meta.profile_num));
    }
    false
}

/// The timed rule for a notice sent at `told`, at `now`.
pub(super) fn decide(told: Option<i64>, now: i64, typed_at: Option<i64>) -> Would {
    let w = Watched { open_at: 0, dead_at: 0, exempt: true, clean_per_h: 0.0, long_background: false, lost_work: 0.0, gain: 0.0, noticed_at: told };
    exec::decide(&w, &At { at: now, typed_at })
}

pub(super) fn notice_body(from: u8, to: u8) -> String {
    format!(
        "marspot：账号 P{from} 拒绝了这个会话，这个窗格将在 {NOTICE_S} 秒后切换到账号 P{to}。\
         切换会结束正在进行的回合、后台任务和后台子代理。对话会在新账号上接着进行，切换后 marspot 会通知你继续。\
         到时窗格里会倒数 5 秒，人可以按 c 取消。这条消息不用回复。"
    )
}

/// `running=` of a move: what runs under claude, and the background
/// tasks the worker read at its last scan.
pub(super) fn running_word(tool: bool, work: bool, turn: bool, helpers: bool, sid: u64) -> String {
    let b = u8::from;
    format!("running=tool={}/work={}/turn={}/helpers={}/{}", b(tool), b(work), b(turn), b(helpers), super::super::allocation_exec::open_word(sid))
}

#[cfg(test)]
mod tests {
    use super::*;
    use marspot_agent::sched::level2::exec::{TYPED_MAX_S, TYPED_QUIET_S};

    #[test]
    fn refused_timed_tells_then_moves_a_minute_later_unless_someone_types() {
        assert_eq!(decide(None, 100, None), Would::Notify);
        assert_eq!(decide(Some(100), 100 + NOTICE_S - 1, None), Would::Wait);
        assert_eq!(decide(Some(100), 100 + NOTICE_S, None), Would::Switch);
        let due = 100 + NOTICE_S;
        assert_eq!(decide(Some(100), due, Some(due - 1)), Would::Wait);
        assert_eq!(decide(Some(100), due - 1 + TYPED_QUIET_S, Some(due - 1)), Would::Switch);
        assert_eq!(decide(Some(100), due + TYPED_MAX_S, Some(due + TYPED_MAX_S)), Would::Switch);
        let body = notice_body(1, 3);
        assert!(body.contains("P1") && body.contains("P3") && body.contains("60 秒"), "{body}");
        assert!(running_word(true, false, true, false, 9_999_991).ends_with("tool=1/work=0/turn=1/helpers=0/tasks=-/oldest_s=-"));
    }

    #[test]
    fn refused_timed_a_move_told_stays_until_it_is_made_unless_its_target_stops_answering() {
        let told = Some((7, 100));
        let open = |_: u8| false;
        let hold = || Move::Hold("cooling down");
        // a choice that flips to holding or to another target changes nothing,
        // inside the minute or in the typing grace after it
        assert_eq!(damped(told, hold(), open), Move::To(7));
        assert_eq!(damped(told, Move::To(5), open), Move::To(7));
        // the target stopped answering: the choice made now
        let shut = |p: u8| p == 7;
        assert_eq!(damped(told, Move::To(5), shut), Move::To(5));
        assert_eq!(damped(told, hold(), shut), hold());
        assert_eq!(damped(None, hold(), open), hold());
    }

    #[test]
    fn refused_timed_a_switch_taken_over_says_how_long_after_the_refusal_it_comes() {
        // noticed at 100, refused at 130, seen at 140: the switch at 160 is 30 s late
        assert_eq!(late_s(100, Some(130), 140), 30);
        // the deadline already passed: the switch is now
        assert_eq!(late_s(100, Some(150), 200), 50);
        assert_eq!(late_s(100, None, 140), 20);
    }
}
