//! The on-screen answers of a switch: which dialog claude puts up after
//! the restart is answered here, with which key, and which is left to
//! the person with a note.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use marspot_peer::control::AgentKind;

use super::copy_trace::CopyTrace;
use crate::plugins::helpers::dialogs::{Ask, Look, Press, account_question, look};
use crate::plugins::pty_op::{self, answer::Answer};

/// The note for an account question whose choices are not all read, or
/// the one asked with an API key on, which is never answered here.
const ACCOUNT_UNREAD: &str = "claude asks which account this session continues as; answer it in the pane";

/// How long a question must stay up after its Enter to count as asked
/// again: claude may draw it once more as it takes the answer and take
/// it down a moment later.
const ASKED_AGAIN_AFTER: Duration = Duration::from_secs(3);

/// How often the copy question is looked at again while the copy it
/// was answered with is being written.
const COPYING_RELOOK: Duration = Duration::from_secs(1);

/// The on-screen answers: one Enter per question, and only the questions
/// this switch may answer; any other one, or one still up after its
/// Enter, is the person's, and the note says which.  A session of
/// another account is copied: every profile is the owner's own.  With
/// `copy`, the Enter that copies it is judged on the copy appearing,
/// and the question still up while the copy is written is not asked
/// again.
pub(in crate::plugins::claudecode) fn answers(dir: Option<PathBuf>, trusted: Arc<AtomicBool>, bypass: bool, copy: Option<CopyTrace>) -> pty_op::answer::LookFn {
    // questions Enter went to, and the arrow keys pressed in each
    let state: Mutex<(Vec<Ask>, Vec<(Ask, usize)>)> = Mutex::new((Vec::new(), Vec::new()));
    Arc::new(move |screen: &str, since_key: Option<Duration>| {
        // the conversation is up: what reads like a dialog is quoted in it
        if pty_op::composer_on_screen(screen) {
            return Answer::Nothing;
        }
        let d = match look(AgentKind::Claude, screen, None) {
            Look::Ask(d) => d,
            _ if account_question(screen) => return Answer::Stop(ACCOUNT_UNREAD.to_string()),
            _ => return Answer::Nothing,
        };
        if dir.is_none() && matches!(d.ask, Ask::Trust | Ask::Bypass) {
            return Answer::Stop(format!("the folder is not known; answer the {} dialog in the pane", d.ask.word()));
        }
        let mut state = state.lock().unwrap();
        let (entered, arrows) = &mut *state;
        // claude takes the question down once the copy is written
        if d.ask == Ask::OwnerCopy && entered.contains(&d.ask) && copy.as_ref().is_some_and(CopyTrace::taken) {
            return Answer::Again(since_key.unwrap_or_default() + COPYING_RELOOK);
        }
        let moved = arrows.iter().find(|(a, _)| *a == d.ask).map_or(0, |(_, n)| *n);
        let folder = dir.as_deref().map_or(String::new(), |p| p.display().to_string());
        let left = match d.ask {
            _ if entered.contains(&d.ask) && since_key.is_some_and(|t| t < ASKED_AGAIN_AFTER) => {
                return Answer::Again(ASKED_AGAIN_AFTER);
            }
            _ if entered.contains(&d.ask) => Some(format!(
                "claude asks about {} again: still up {} s after it was answered; answer it in the pane",
                d.ask.word(),
                ASKED_AGAIN_AFTER.as_secs()
            )),
            _ if d.press() != Press::Enter && moved >= d.options.len() => {
                let (ask, yes) = (d.ask.word(), &d.options[d.yes]);
                Some(format!("the cursor of the {ask} dialog does not reach yes (\"{yes}\"); answer it in the pane"))
            }
            Ask::Trust if !trusted.load(Ordering::Relaxed) => {
                Some(format!("{folder} needs trusting by hand: no account has trusted it; answer the trust dialog in the pane"))
            }
            Ask::Trust if !dir.as_deref().is_some_and(|p| d.is_about(p)) => {
                Some(format!("claude asks to trust {}, not {folder}; answer it in the pane", d.dirs_text()))
            }
            Ask::Bypass if !bypass => Some(
                "bypass permissions mode needs confirming by hand: the session did not run in it; answer it in the pane"
                    .to_string(),
            ),
            _ => None,
        };
        if let Some(note) = left {
            return Answer::Stop(note);
        }
        let press = d.press();
        match arrows.iter_mut().find(|(a, _)| *a == d.ask) {
            _ if press == Press::Enter => entered.push(d.ask),
            Some((_, n)) => *n += 1,
            None => arrows.push((d.ask, 1)),
        }
        let about = match d.ask {
            Ask::Owner | Ask::OwnerCopy => format!("toward \"{}\"", d.options[d.yes]),
            Ask::Trust | Ask::Bypass => format!("about {folder}"),
        };
        let text = format!("{} dialog {about}: {press:?}", d.ask.word());
        match copy.as_ref().filter(|_| d.ask == Ask::OwnerCopy && press == Press::Enter) {
            Some(c) => {
                c.arm();
                Answer::PressWitnessed(press.bytes(), text, c.witness())
            }
            None => Answer::Press(press.bytes(), text),
        }
    })
}
