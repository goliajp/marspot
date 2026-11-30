//! [`StepKind::Send`] and [`StepKind::SendJob`]: bytes typed into the
//! pane, given or made by a job.

use super::{Job, MAX_PAYLOAD, OpOutcome, OpRunner, Step, Typed};
use crate::plugins::{LogLevel, PaneSessionHost};

impl OpRunner {
    pub(super) fn send_job(&mut self, host: &dyn PaneSessionHost, step: &Step, job: &Job, unready: Vec<u8>) -> bool {
        match job.settle() {
            Ok(text) => self.send(host, step, text.into_bytes()),
            Err(partial) => {
                let sid = host.shelld_session_id();
                let why = format!("pane {sid}: the line was not made in time; typing it with what was ready");
                host.log(LogLevel::Warn, &format!("{}.line_unready", self.op.name), &why);
                self.send(host, step, partial.map_or(unready, String::into_bytes))
            }
        }
    }

    pub(super) fn send(&mut self, host: &dyn PaneSessionHost, step: &Step, bytes: Vec<u8>) -> bool {
        if bytes.len() > MAX_PAYLOAD {
            let err = format!("{} B exceeds the {MAX_PAYLOAD} B cap", bytes.len());
            self.finish(host, OpOutcome::Failed { step: self.at, label: step.label, err });
            return true;
        }
        // Where to start reading for what the line produces.  Taken
        // here rather than when a later step first runs, because a
        // program that starts quickly can take the terminal in the gap
        // between the two -- and a step that only looks at bytes
        // written after itself then sees nothing and concludes the pane
        // never drew.  Measured end to end: the stand-in painted at :31
        // and `await_tui_ready` began at :32, waited thirty seconds and
        // gave up on a pane that was already showing a full screen.
        self.sent_len = Some(self.env.output_len(host.shelld_session_id()));
        if let Err(err) = self.type_into(host, Typed::Bytes(&bytes)) {
            self.finish(host, OpOutcome::Failed { step: self.at, label: step.label, err });
        }
        true
    }
}
