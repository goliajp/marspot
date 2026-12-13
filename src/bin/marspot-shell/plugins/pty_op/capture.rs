//! [`StepKind::CaptureComposer`]: what the person left unsent in the
//! pane's input box, held for the end of the run.

use std::sync::Arc;

use super::{Job, LogLevel, OpRunner, PaneSessionHost, delivered_not_typed};

impl OpRunner {
    /// Read the composer into `job`; `ours` is the line this run put
    /// there itself, which is not carried.
    pub(super) fn capture_composer(
        &mut self,
        host: &dyn PaneSessionHost,
        job: &Arc<Job>,
        ours: Option<&str>,
    ) -> bool {
        let sid = host.shelld_session_id();
        // A screen we cannot read means we do not know whether
        // anything was there, and the only safe reading of
        // "do not know" is "nothing" -- pasting a guess into
        // someone's input box is worse than losing a line they
        // can retype. It is logged either way so the choice is
        // visible afterwards.
        let unsent = self.env.pane_unsent(sid);
        // Ours is not theirs. Taken off the front rather than
        // matched whole, because the person may have started
        // typing after it -- that part is theirs and travels.
        let unsent = match (&unsent, ours) {
            (Some(t), Some(ours)) if t.trim_start().starts_with(ours) => {
                let rest = t.trim_start()[ours.len()..].trim();
                host.log(
                    LogLevel::Info,
                    &format!("{}.composer_ours", self.op.name),
                    &format!(
                        "pane {sid}: {} chars of it were ours and are not carried",
                        ours.chars().count()
                    ),
                );
                (!rest.is_empty()).then(|| rest.to_string())
            }
            _ => unsent,
        };
        // Someone else's message is not the person's unsent text,
        // however much it looks like it from the grid.
        let unsent = match &unsent {
            Some(t) if delivered_not_typed(t) => {
                host.log(
                    LogLevel::Info,
                    &format!("{}.composer_delivered", self.op.name),
                    &format!(
                        "pane {sid}: the composer holds a message delivered to it, \
                         not typed; not carried"
                    ),
                );
                None
            }
            _ => unsent,
        };
        match &unsent {
            Some(t) => host.log(
                LogLevel::Info,
                &format!("{}.composer_held", self.op.name),
                &format!("pane {sid}: holding {} unsent chars", t.chars().count()),
            ),
            None => host.log(
                LogLevel::Info,
                &format!("{}.composer_empty", self.op.name),
                &format!("pane {sid}: nothing unsent to carry across"),
            ),
        }
        job.finish(Ok(unsent));
        true
    }
}
