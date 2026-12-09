//! What the executor tells a session, and where it keeps the ladder.
//!
//! Every message goes to the session's own inbox, never into the
//! composer, and asks for no reply.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use marspot_agent::sched::level2::exec::NOTICE_S;

use super::super::heads_up;

const TAG: &str = "sched.exec.told";

#[cfg(test)]
thread_local! {
    /// What this thread told sessions: (sid, number, body).
    pub(in crate::plugins::claudecode) static SAID: std::cell::RefCell<Vec<(u64, u8, String)>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn send(sid: u64, claude_pid: i32, profile: u8, body: String, delivered: Arc<AtomicBool>) {
    #[cfg(test)]
    SAID.with(|s| s.borrow_mut().push((sid, profile, body.clone())));
    heads_up::send_to(sid, profile, body, delivered, TAG, move || heads_up::inbox_of(claude_pid));
}

/// The notice of a planned switch, `NOTICE_S` ahead; `delivered` is set
/// once the inbox has it.
pub(in crate::plugins::claudecode) fn notice(sid: u64, claude_pid: i32, from: u8, to: u8, delivered: Arc<AtomicBool>) {
    send(sid, claude_pid, from, notice_body(from, to), delivered);
}

pub(super) fn notice_body(from: u8, to: u8) -> String {
    format!(
        "marspot：为了用好各账号的额度，这个窗格将在 {NOTICE_S} 秒后从账号 P{from} 切换到 P{to}。\
         请现在把手上的事做完或保存进度：切换会结束正在进行的回合、后台任务和后台子代理。\
         对话会在新账号上接着进行，切换后 marspot 会通知你继续。到时窗格里会倒数 5 秒，人可以按 c 取消。这条消息不用回复。"
    )
}

/// A noticed switch is called off: carry on as before.
pub(in crate::plugins::claudecode) fn carry_on(sid: u64, claude_pid: i32, profile: u8) {
    send(sid, claude_pid, profile, carry_on_body(), Arc::new(AtomicBool::new(false)));
}

/// A pane that waited on its account for the five-hour window: it has
/// renewed, go on.
pub(in crate::plugins::claudecode) fn five_renewed(sid: u64, claude_pid: i32, profile: u8) {
    send(sid, claude_pid, profile, five_renewed_body(profile), Arc::new(AtomicBool::new(false)));
}

pub(super) fn five_renewed_body(profile: u8) -> String {
    format!("marspot：账号 P{profile} 的 5 小时额度已经恢复。请接着做被拒绝前在做的事；如果你在等用户回答，或者任务已经做完，就继续等用户。这条消息不用回复。")
}

pub(super) fn carry_on_body() -> String {
    "marspot：之前提醒的账号切换不需要了，请照常继续，后台任务也可以照常启动。这条消息不用回复。".to_string()
}

/// Said to a session after a planned switch.
pub(in crate::plugins::claudecode) fn after_switch(from: u8, to: u8) -> String {
    format!(
        "marspot 按计划把这个会话从账号 P{from} 换到了 P{to}，对话已经接上。请接着做切换前在做的事；如果你在等用户回答，或者任务已经做完，就继续等用户。\
         换账号时还在运行的后台任务和后台子代理已经被结束了，需要的话请检查并重新启动"
    )
}

pub(super) fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("txt.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

impl super::Exec {
    /// Keeps the ladder when it changed, and logs its counters when they
    /// changed, at most once per full pass.
    pub(super) fn save(&mut self, full: usize, log: &mut Vec<(&'static str, String)>) {
        let words = self.ladder.words();
        if words != self.said.0 && full > self.said.1 {
            log.push(("sched.gate", words.clone()));
            self.said = (words, full);
        }
        let text = self.ladder.encode() + &self.held.counted_line() + &self.held.held_line();
        if text == self.saved {
            return;
        }
        if let Err(e) = write_atomic(&self.path, &text) {
            log.push(("sched.gate.save_failed", format!("{e}")));
        }
        self.saved = text;
    }
}
