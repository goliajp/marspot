//! The same answers for a conversation handed to claude from another
//! agent, or from claude on another account: claude resumes the pane's
//! session on profile `to`, and may open on the trust, bypass or account
//! questions exactly as after an account switch.

use std::path::{Path, PathBuf};

use super::{Before, CopyTrace, arm_before, arm_unplaced, ran_in_bypass};
use crate::plugins::pty_op::PtyOp;

/// What a handoff knows about the claude it starts.
pub(in crate::plugins) struct HandoffStart<'a> {
    /// `$HOME`, where the profiles are.
    pub home: &'a Path,
    pub to: u8,
    /// The config dir the line starts claude under.
    pub config: &'a Path,
    /// Where the line runs, when known.
    pub dir: Option<String>,
    /// The claude session the pane ran before, under its config dir:
    /// only its bypass mode lets the bypass question be answered.
    pub ran: Option<(PathBuf, String)>,
    pub sid: u64,
    /// The step that types the line.
    pub line: &'static str,
}

impl HandoffStart<'_> {
    /// Whether the config dir is profile `to`'s own: the trust key and
    /// the copy are looked for there only.
    fn own_profile(&self) -> bool {
        self.config == super::super::profiles::profile_dir(self.home, self.to)
    }
}

/// The trace of the copy claude makes of session `resumed` when it asks
/// which account it goes on as; None when it cannot be followed.
pub(in crate::plugins) fn handoff_trace(
    s: &HandoffStart,
    resumed: Option<&str>,
) -> Option<CopyTrace> {
    s.own_profile()
        .then(|| CopyTrace::of(s.home, s.to, s.config, resumed?))
        .flatten()
}

/// `op` answering claude's questions as an account switch does, the
/// trust key carried before the line when the folder is known; with
/// the folder not known, trust and bypass are left to the person.
pub(in crate::plugins) fn arm_handoff(
    op: PtyOp,
    s: HandoffStart,
    copy: Option<CopyTrace>,
) -> PtyOp {
    let bypass = s
        .ran
        .as_ref()
        .is_some_and(|(config, uuid)| ran_in_bypass(config, uuid, s.sid));
    match s.dir.clone().filter(|_| s.own_profile()) {
        Some(dir) => arm_before(
            op,
            Before {
                home: s.home.to_path_buf(),
                to: s.to,
                dir,
                bypass,
            },
            copy,
            s.line,
        ),
        None => arm_unplaced(op, copy),
    }
}
