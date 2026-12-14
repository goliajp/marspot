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
//! note, rather than at the step's deadline.  A key pressed with a
//! [`Witness`] is judged on the witness instead: a program may work for
//! seconds on a key before it draws again (claude copying a long
//! session draws nothing while it copies).  Its bound runs from the key
//! and the step's deadline from the step: whichever comes first ends a
//! wait the witness has not settled, as a failure with its note.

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

/// Most output since the line a held pane's screen is rebuilt from to
/// look for an input box: a new conversation's first screen is a few
/// KB.
const HELD_REPLAY_MAX: u64 = 64 * 1024;

/// What a still screen calls for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Nothing,
    /// Send these bytes; the text goes in the log.
    Press(&'static [u8], String),
    /// [`Answer::Press`] for a key whose effect shows elsewhere before
    /// it shows on the pane: while the pane draws nothing after it, the
    /// witness, not [`DRAWN_WITHIN`], says whether it was taken.
    PressWitnessed(&'static [u8], String, Witness),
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

/// Evidence that a key was taken which does not depend on the pane
/// drawing: something the program writes as it acts on the key.
#[derive(Clone)]
pub struct Witness {
    /// `true` once the evidence is there.
    pub taken: Arc<dyn Fn() -> bool + Send + Sync>,
    /// How long after the key the evidence may take to appear; a pane
    /// still silent with none by then did not take the key.
    pub within: Duration,
    /// What the evidence is, for the log and the note.
    pub what: String,
}

impl std::fmt::Debug for Witness {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Witness({}, within {:?})", self.what, self.within)
    }
}

impl PartialEq for Witness {
    fn eq(&self, o: &Self) -> bool {
        Arc::ptr_eq(&self.taken, &o.taken) && self.within == o.within && self.what == o.what
    }
}

impl Eq for Witness {}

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
    pressed: Option<Pressed>,
}

/// The last key.
struct Pressed {
    /// The output length when it went in.
    len: u64,
    at: Instant,
    text: String,
    witness: Option<Witness>,
    /// The witness has seen its evidence.
    taken: bool,
}

/// What a pane that drew nothing since the last key says about it.
enum Silent {
    Wait,
    /// The witness saw the key taken just now: this text goes in the log.
    Taken(String),
    Failed(String),
}

impl Pressed {
    fn silent(&mut self, now: Instant) -> Silent {
        let since = now.saturating_duration_since(self.at);
        if since < DRAWN_WITHIN || self.taken {
            return Silent::Wait;
        }
        let Some(w) = &self.witness else {
            return Silent::Failed(format!(
                "{}: not answered, the pane drew nothing in the {} s after the key; answer it in the pane",
                self.text,
                DRAWN_WITHIN.as_secs()
            ));
        };
        if (w.taken)() {
            self.taken = true;
            let ms = since.as_millis();
            return Silent::Taken(format!("{}: taken, {} {ms} ms after the key; waiting for the pane to draw", self.text, w.what));
        }
        if since < w.within {
            return Silent::Wait;
        }
        Silent::Failed(format!(
            "{}: not answered, the pane drew nothing and no {} in the {} s after the key; answer it in the pane",
            self.text,
            w.what,
            w.within.as_secs()
        ))
    }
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
            if let Some(p) = seen.pressed.as_mut()
                && p.len == len
            {
                let silent = p.silent(now);
                drop(seen);
                return self.on_silent(host, silent);
            }
            // a second look holds the wait only until it is due: a pane
            // that never goes still past then is left to the usual ends
            let pending = seen.again_at.is_some_and(|t| now < t);
            let due = seen.again_at.is_some_and(|t| now >= t);
            // a few bytes after a key (a status line, the cursor) are not
            // the key drawn: until the screen since the key has been read,
            // it may still be the dialog, and a pause after those bytes
            // is no first frame
            let unread = seen.pressed.as_ref().is_some_and(|p| {
                seen.read_at.is_none_or(|r| r <= p.len) && now.saturating_duration_since(p.at) < DRAWN_WITHIN
            });
            if quiet < STILL_FOR || (seen.read_at == Some(len) && !due) {
                return pending || unread;
            }
            (seen.read_at, seen.again_at) = (Some(len), None);
            seen.pressed.as_ref().map(|p| now.saturating_duration_since(p.at))
        };
        let sid = host.shelld_session_id();
        let Some(screen) = self.screen_since_line(sid, len) else { return false };
        match (a.look)(&screen, since_key) {
            Answer::Nothing => false,
            Answer::Again(after) => {
                let mut seen = a.seen.lock().unwrap();
                let from = seen.pressed.as_ref().map_or(now, |p| p.at);
                seen.again_at = Some(from + after);
                true
            }
            Answer::Stop(err) => self.stop_on_dialog(host, err),
            Answer::Done(why) => {
                host.log(LogLevel::Info, &format!("{}.dialog", self.op.name), &format!("sid={sid} {why}"));
                self.finish(host, OpOutcome::Done);
                true
            }
            Answer::Press(bytes, text) => self.press(host, &a, len, now, (bytes, text, None)),
            Answer::PressWitnessed(bytes, text, w) => self.press(host, &a, len, now, (bytes, text, Some(w))),
        }
    }

    fn press(
        &mut self,
        host: &dyn PaneSessionHost,
        a: &Answerer,
        len: u64,
        now: Instant,
        (bytes, text, witness): (&'static [u8], String, Option<Witness>),
    ) -> bool {
        let sid = host.shelld_session_id();
        let tag = format!("{}.answered", self.op.name);
        match self.env.io().send(sid, bytes) {
            Ok(()) => host.log(LogLevel::Info, &tag, &format!("sid={sid} {text}")),
            Err(e) => host.log(LogLevel::Warn, &tag, &format!("sid={sid} {text}: key not sent: {e}")),
        }
        a.seen.lock().unwrap().pressed = Some(Pressed { len, at: now, text, witness, taken: false });
        true
    }

    /// At the step's deadline, a key the pane has drawn nothing since
    /// and whose witness has not seen its evidence ends the run failed
    /// with the witness's note: the witness's bound runs from the key,
    /// which may have gone in late in the step, and a first frame
    /// "drawn late" would unlock the pane with the dialog still up.
    /// `true` = ended.
    pub(super) fn witness_ran_out(&mut self, host: &dyn PaneSessionHost, len: u64) -> bool {
        let Some(a) = self.op.answer.clone() else { return false };
        let now = self.env.instant();
        let err = match a.seen.lock().unwrap().pressed.as_ref() {
            Some(p @ Pressed { witness: Some(w), taken: false, .. }) if p.len == len && !(w.taken)() => format!(
                "{}: not answered, the pane drew nothing and no {} by the step's deadline, {} s after the key; answer it in the pane",
                p.text,
                w.what,
                now.saturating_duration_since(p.at).as_secs()
            ),
            _ => return false,
        };
        self.stop_on_dialog(host, err)
    }

    /// The pane's screen as the program draws it: for a held pane,
    /// rebuilt from the output since the line up to `len`.
    pub(super) fn screen_since_line(&self, sid: u64, len: u64) -> Option<String> {
        if self.op.hold_screen {
            let from = self.line_start();
            if len.saturating_sub(from) > HELD_REPLAY_MAX {
                return None;
            }
            self.env.pane_screen_of_span(sid, from, len)
        } else {
            self.env.pane_screen(sid)
        }
    }

    fn on_silent(&mut self, host: &dyn PaneSessionHost, silent: Silent) -> bool {
        match silent {
            Silent::Wait => true,
            Silent::Taken(said) => {
                let sid = host.shelld_session_id();
                host.log(LogLevel::Info, &format!("{}.dialog", self.op.name), &format!("sid={sid} {said}"));
                true
            }
            Silent::Failed(err) => self.stop_on_dialog(host, err),
        }
    }

    pub(super) fn stop_on_dialog(&mut self, host: &dyn PaneSessionHost, err: String) -> bool {
        let sid = host.shelld_session_id();
        host.log(LogLevel::Info, &format!("{}.dialog", self.op.name), &format!("sid={sid} {err}"));
        let label = self.op.steps.get(self.at).map_or("end", |s| s.label);
        self.finish(host, OpOutcome::Failed { step: self.at, label, err });
        true
    }
}
