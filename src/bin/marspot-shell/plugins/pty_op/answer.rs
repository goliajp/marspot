//! A dialog a restarted program puts up before its first frame,
//! answered from inside the run: every `AwaitQuiet` step of a run that
//! carries an answerer shows it the screen.
//!
//! The run already holds the pane: its keys are locked and its card is
//! up, so nothing the person types lands in the dialog while this
//! answers it, and the lock lifts when the run ends, however it ends.
//! What to answer is the plugin's to say; this only shows it the screen
//! once the pane has gone still and presses what it is told, or ends
//! the run with the note it gives.  Until the pane draws after a key,
//! the screen is still the dialog the key went to, and the wait goes
//! on, as it does until the screen since the key has been read once
//! (or the key is [`DRAWN_WITHIN`] old); a key after which the pane
//! draws nothing at all within
//! [`DRAWN_WITHIN`] did not answer anything: the run ends then, with a
//! note, rather than at the step's deadline.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{LogLevel, OpOutcome, OpRunner, PaneSessionHost};

/// How long the pane must be still before its screen is read: a
/// dialog is drawn in one burst.
const STILL_FOR: Duration = Duration::from_millis(300);

/// How soon a key the program took shows on the pane: an arrow key
/// moves the cursor and Enter takes the dialog down, each a redraw of
/// a few ms.  Nothing at all by then is a key not taken or not sent.
pub const DRAWN_WITHIN: Duration = Duration::from_secs(2);

/// What a still screen calls for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Nothing,
    /// Send these bytes; the text goes in the log.
    Press(&'static [u8], String),
    /// A dialog that is the person's to answer: the run ends failed with
    /// this text, which the card left over the unlocked pane shows.
    Stop(String),
    /// Nothing is left for the run to do: it ends done, with this text
    /// in the log, without waiting for a pane that has no reason to draw.
    Done(String),
    /// Too soon to tell: look at the screen again once this long has
    /// passed since the last key, whether or not the pane drew since.
    /// Until then the wait goes on: a screen still being judged is not
    /// a first frame.
    Again(Duration),
}

/// What the plugin is shown: the still screen, and how long ago the
/// last key went in, if one did.
pub type LookFn = Arc<dyn Fn(&str, Option<Duration>) -> Answer + Send + Sync>;

#[derive(Clone)]
pub struct Answerer {
    look: LookFn,
    seen: Arc<Mutex<Seen>>,
}

#[derive(Default)]
struct Seen {
    /// The output length the screen was last read at: one read per
    /// still screen.
    read_at: Option<u64>,
    /// A read asked for whatever the output does.
    again_at: Option<Instant>,
    /// The last key: the output length when it went in, when, and what.
    pressed: Option<(u64, Instant, String)>,
}

impl Answerer {
    pub fn new(look: LookFn) -> Self {
        Self { look, seen: Arc::new(Mutex::new(Seen::default())) }
    }
}

impl OpRunner {
    /// Read a still screen and answer what it shows; `true` = a key went
    /// in or a look is still due, and the wait goes on, or the run ended.
    pub(super) fn answer_dialog(&mut self, host: &dyn PaneSessionHost, len: u64, quiet: Duration) -> bool {
        let Some(a) = self.op.answer.clone() else { return false };
        let now = self.env.instant();
        let since_key = {
            let mut seen = a.seen.lock().unwrap();
            // the dialog the key went to is still what the pane shows,
            // however long it has been still: not a first frame yet
            if let Some((at_len, at, text)) = &seen.pressed
                && *at_len == len
            {
                if now.saturating_duration_since(*at) < DRAWN_WITHIN {
                    return true;
                }
                let err = format!(
                    "{text}: not answered, the pane drew nothing in the {} s after the key; answer it in the pane",
                    DRAWN_WITHIN.as_secs()
                );
                drop(seen);
                return self.stop_on_dialog(host, err);
            }
            // a second look holds the wait only until it is due: a pane
            // that never goes still past then is left to the usual ends
            let pending = seen.again_at.is_some_and(|t| now < t);
            let due = seen.again_at.is_some_and(|t| now >= t);
            // a few bytes after a key (a status line, the cursor) are not
            // the key drawn: until the screen since the key has been read,
            // it may still be the dialog, and a pause after those bytes
            // is no first frame
            let unread = seen.pressed.as_ref().is_some_and(|(at_len, at, _)| {
                seen.read_at.is_none_or(|r| r <= *at_len) && now.saturating_duration_since(*at) < DRAWN_WITHIN
            });
            if quiet < STILL_FOR || (seen.read_at == Some(len) && !due) {
                return pending || unread;
            }
            (seen.read_at, seen.again_at) = (Some(len), None);
            seen.pressed.as_ref().map(|(_, at, _)| now.saturating_duration_since(*at))
        };
        let sid = host.shelld_session_id();
        let Some(screen) = self.screen_since_line(sid, len) else { return false };
        match (a.look)(&screen, since_key) {
            Answer::Nothing => false,
            Answer::Again(after) => {
                let mut seen = a.seen.lock().unwrap();
                let from = seen.pressed.as_ref().map_or(now, |(_, at, _)| *at);
                seen.again_at = Some(from + after);
                true
            }
            Answer::Stop(err) => self.stop_on_dialog(host, err),
            Answer::Done(why) => {
                host.log(LogLevel::Info, &format!("{}.dialog", self.op.name), &format!("sid={sid} {why}"));
                self.finish(host, OpOutcome::Done);
                true
            }
            Answer::Press(bytes, text) => {
                let tag = format!("{}.answered", self.op.name);
                match self.env.io().send(sid, bytes) {
                    Ok(()) => host.log(LogLevel::Info, &tag, &format!("sid={sid} {text}")),
                    Err(e) => host.log(LogLevel::Warn, &tag, &format!("sid={sid} {text}: key not sent: {e}")),
                }
                a.seen.lock().unwrap().pressed = Some((len, now, text));
                true
            }
        }
    }

    fn stop_on_dialog(&mut self, host: &dyn PaneSessionHost, err: String) -> bool {
        let sid = host.shelld_session_id();
        host.log(LogLevel::Info, &format!("{}.dialog", self.op.name), &format!("sid={sid} {err}"));
        let label = self.op.steps.get(self.at).map_or("end", |s| s.label);
        self.finish(host, OpOutcome::Failed { step: self.at, label, err });
        true
    }
}
