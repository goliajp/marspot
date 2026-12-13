/// What to say to a session that has just been resumed on another
/// account, by hand or by the sweep.
///
/// No reading of the transcript separates "finished" from "cut off"
/// after the fact, so it carries both branches and can be said in
/// either state: carry on if something was interrupted, stay put if
/// nothing was.  Tried by hand across every agent pane on 2026-09-30 —
/// nothing was woken that should have stayed asleep, and nothing that
/// had been cut off was missed.  Naming the idle case is what buys
/// that; without it the earlier wording still nudged an idle session
/// into finding something to continue.
pub(crate) fn resume_word() -> String {
    std::env::var("MARSPOT_CC_RESUME_WORD").unwrap_or_else(|_| {
        "账号切换已完成。如果切换或额度拒绝打断了正在做的任务，请先核对已保存的下一步，以及已经启动的后台作业和它们的输出，再继续未完成的工作。不要重复启动原作业。如果任务已经完成、在等用户答复，或用户明确要求暂停，请继续等待。".to_string()
    })
}

/// Both hosts use the same continuation rule after a quota warning.
/// The caller can add an observation about work its own switch ended.
pub(crate) fn after_quota_warning(ended: Option<&str>) -> String {
    std::env::var("MARSPOT_CC_RESUME_WORD").unwrap_or_else(|_| {
        let word = "额度提醒里说的账号切换已经完成。如果你是因为额度提醒停下的，或者在等这次切换，现在就接着做切换前在做的任务。先核对已保存的下一步和原作业结果。\
                    如果你在等用户回答、用户明确暂停，或者任务已经做完，就继续等用户";
        match ended {
            Some(note) => format!("{word}。{note}"),
            None => word.to_string(),
        }
    })
}

/// What to say to a session started again on the account it was on,
/// after a switch to account `to` left the pane without it.
pub(crate) fn after_failed_switch(to: &str) -> String {
    format!(
        "换到账号 {to} 没有成功，会话已经在原来的账号上重新打开。如果有刚被打断的工作请继续，如果是 idle 状态请保持"
    )
}
