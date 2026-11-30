//! [`StepKind::Send`] and [`StepKind::SendJob`]: bytes typed into the
//! pane, given or made by a job.

use super::{Job, MAX_PAYLOAD, OpOutcome, OpRunner, Step, Typed};
use crate::plugins::{LogLevel, PaneSessionHost};

impl OpRunner {
    pub(super) fn send_job(&mut self, host: &dyn PaneSessionHost, step: &Step, job: &Job, unready: Vec<u8>) -> bool {
        let (bytes, on_typed) = match job.settle() {
            Ok((text, on_typed)) => (text.into_bytes(), on_typed),
            Err(offer) => {
                let sid = host.shelld_session_id();
                let why = format!("pane {sid}: the line was not made in time; typing it with what was ready");
                host.log(LogLevel::Warn, &format!("{}.line_unready", self.op.name), &why);
                match offer {
                    Some((text, on_typed)) => (text.into_bytes(), Some(on_typed)),
                    None => (unready, None),
                }
            }
        };
        match self.write(host, bytes) {
            Ok(()) => on_typed.into_iter().for_each(|f| f()),
            // settled stays settled: nothing typed, nothing recorded
            Err(err) => self.finish(host, OpOutcome::Failed { step: self.at, label: step.label, err }),
        }
        true
    }

    pub(super) fn send(&mut self, host: &dyn PaneSessionHost, step: &Step, bytes: Vec<u8>) -> bool {
        if let Err(err) = self.write(host, bytes) {
            self.finish(host, OpOutcome::Failed { step: self.at, label: step.label, err });
        }
        true
    }

    fn write(&mut self, host: &dyn PaneSessionHost, bytes: Vec<u8>) -> Result<(), String> {
        if bytes.len() > MAX_PAYLOAD {
            return Err(format!("{} B exceeds the {MAX_PAYLOAD} B cap", bytes.len()));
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
        self.type_into(host, Typed::Bytes(&bytes))
    }
}
