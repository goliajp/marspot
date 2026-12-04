//! A dialog a restarted program puts up before its first frame,
//! answered from inside the run.
//!
//! The run already holds the pane: its keys are locked and its card is
//! up, so nothing the person types lands in the dialog while this
//! answers it, and the lock lifts when the run ends, however it ends.
//! What to answer is the plugin's to say; this only shows it the screen
//! once the pane has gone still and presses what it is told.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::{LogLevel, OpRunner, PaneSessionHost};

/// How long the pane must be still before its screen is read: a
/// dialog is drawn in one burst.
const STILL_FOR: Duration = Duration::from_millis(300);

/// What a still screen calls for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Nothing,
    /// Send these bytes; the text goes in the log.
    Press(&'static [u8], String),
    /// A line for the log, and nothing pressed.
    Say(String),
}

pub type LookFn = Arc<dyn Fn(&str) -> Answer + Send + Sync>;

#[derive(Clone)]
pub struct Answerer {
    look: LookFn,
    /// The output length the screen was last read at: one read per
    /// still screen.
    read_at: Arc<Mutex<Option<u64>>>,
}

impl Answerer {
    pub fn new(look: LookFn) -> Self {
        Self { look, read_at: Arc::new(Mutex::new(None)) }
    }
}

impl OpRunner {
    /// Read a still screen and answer what it shows; `true` = a key went
    /// in, so the wait goes on.
    pub(super) fn answer_dialog(&mut self, host: &dyn PaneSessionHost, len: u64, quiet: Duration) -> bool {
        let Some(a) = self.op.answer.clone() else { return false };
        if quiet < STILL_FOR {
            return false;
        }
        {
            let mut read_at = a.read_at.lock().unwrap();
            if *read_at == Some(len) {
                return false;
            }
            *read_at = Some(len);
        }
        let sid = host.shelld_session_id();
        let Some(screen) = self.screen_since_line(sid, len) else { return false };
        match (a.look)(&screen) {
            Answer::Nothing => false,
            Answer::Say(text) => {
                host.log(LogLevel::Info, &format!("{}.dialog", self.op.name), &format!("sid={sid} {text}"));
                false
            }
            Answer::Press(bytes, text) => {
                let tag = format!("{}.answered", self.op.name);
                match self.env.io().send(sid, bytes) {
                    Ok(()) => host.log(LogLevel::Info, &tag, &format!("sid={sid} {text}")),
                    Err(e) => host.log(LogLevel::Warn, &tag, &format!("sid={sid} {text}: key not sent: {e}")),
                }
                true
            }
        }
    }
}
