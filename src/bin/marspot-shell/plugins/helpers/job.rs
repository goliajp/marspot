//! What a worker job is about and what it is called in the logs.

use super::Job;

impl Job {
    /// The helper it is about; 0 for none.
    pub fn sid(&self) -> u64 {
        match self {
            Job::Wake | Job::Contexts | Job::StopAt => 0,
            Job::Stopped { sid, .. } | Job::StillBlocked { sid } | Job::Release { sid } | Job::Close { sid, .. } | Job::Gone { sid } | Job::Fact { sid, .. } | Job::Redeliver { sid } | Job::Retell { sid } | Job::ReadPrompt { sid, .. } | Job::Lose { sid } | Job::TellLost { sid } | Job::Remind { sid } => *sid,
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Job::Wake => "wake",
            Job::Stopped { .. } => "stopped",
            Job::StillBlocked { .. } => "still_blocked",
            Job::Release { .. } => "release",
            Job::Close { .. } => "close",
            Job::Gone { .. } => "gone",
            Job::Contexts => "contexts",
            Job::StopAt => "stop_at",
            Job::Fact { .. } => "fact",
            Job::Redeliver { .. } => "redeliver",
            Job::Retell { .. } => "retell",
            Job::ReadPrompt { .. } => "read_prompt",
            Job::Lose { .. } => "lose",
            Job::TellLost { .. } => "tell_lost",
            Job::Remind { .. } => "remind",
        }
    }
}
