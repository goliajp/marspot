//! What the target agent shows before the handover is typed into it:
//! claude's questions answered as an account switch answers them, and
//! nothing typed into any agent that is not at its input box.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use marspot_peer::control::AgentKind;

use super::super::ledger::{Ledger, Side};
use super::super::transcript::Agent;
use super::Leaving;
use crate::plugins::claudecode::{self, COPY_SHOWS_WITHIN, CopyTrace, HandoffStart};
use crate::plugins::helpers::dialogs::{Look, account_question, look};
use crate::plugins::pty_op::{self, PtyOp, Step};

fn kind(a: Agent) -> AgentKind {
    match a {
        Agent::Claude => AgentKind::Claude,
        Agent::Codex => AgentKind::Codex,
        Agent::Gemini => AgentKind::Gemini,
        Agent::Kimi => AgentKind::Kimi,
    }
}

/// What the note says `to` shows instead of its input box.
pub(super) fn shown(to: Agent, screen: Option<&str>) -> String {
    let Some(screen) = screen else {
        return "its screen could not be read".into();
    };
    match look(kind(to), screen, None) {
        Look::Ask(d) => format!("it asks the {} question", d.ask.word()),
        _ if to == Agent::Claude && account_question(screen) => {
            "it asks which account this session continues as".into()
        }
        _ => "it shows no input box".into(),
    }
}

/// The step, named `label`, that ends the run unless `to` is at its
/// input box; the note names the handoff document `doc`.
pub(super) fn at_box(to: Agent, doc: PathBuf, label: &'static str) -> Step {
    Step::at_input_box(Arc::new(move |screen| {
        format!(
            "{} is up but {}; the handover was not typed: answer it in the pane, then point it to {}",
            to.display(),
            shown(to, screen),
            doc.display()
        )
    }))
    .named(label)
}

/// The claude a handoff to profile `to` (config dir `config`) starts,
/// in `dir` when known.
pub(super) fn claude_start<'a>(
    home: &'a Path,
    sid: u64,
    leaving: &Leaving,
    to: u8,
    config: &'a Path,
    dir: Option<&Path>,
) -> HandoffStart<'a> {
    let ran = (leaving.agent == Agent::Claude)
        .then(|| {
            leaving
                .session_id
                .clone()
                .map(|id| (leaving.home.clone(), id))
        })
        .flatten();
    HandoffStart {
        home,
        to,
        config,
        dir: dir.map(|d| d.to_string_lossy().into_owned()),
        ran,
        sid,
        line: "start_target",
    }
}

/// `op` answering claude's questions, the Enter that copies the session
/// judged by `copy`; the copy is found before the target is recorded.
pub(super) fn arm_claude(op: PtyOp, start: HandoffStart, copy: Option<CopyTrace>) -> PtyOp {
    let mut op = claudecode::arm_handoff(op, start, copy.clone());
    if let Some(copy) = copy {
        let at = op.index_of("record_target").expect("the handoff op has a record_target step");
        op.steps.splice(at..at, copy_found(copy));
    }
    op
}

/// Once the Enter that copies the session went in, wait for the copy to
/// be found, as long as the account switch waits for it: a look reads
/// at most `READ_PER_CHECK` of the new transcripts, and the record
/// naming the session it was copied from can lie further in, past a
/// long first message.  The looking runs off the main loop; a copy not
/// found by then leaves the ledger on the old session.
fn copy_found(copy: CopyTrace) -> [Step; 2] {
    let job = pty_op::Job::new();
    let look: pty_op::CallFn = {
        let job = Arc::clone(&job);
        Arc::new(move || {
            if !copy.armed() {
                job.finish(Ok(None));
                return Ok(());
            }
            let (copy, job) = (copy.clone(), Arc::clone(&job));
            let until = Instant::now() + COPY_SHOWS_WITHIN;
            marspot_term::threads::Builder::new()
                .name("handoff-copy".into())
                .spawn(move || {
                    while !copy.taken() && Instant::now() < until {
                        std::thread::sleep(Duration::from_millis(250));
                    }
                    job.finish(Ok(None));
                })
                .map(drop)
                .map_err(|e| format!("spawn: {e}"))
        })
    };
    [
        Step::call(look).named("look_for_copy"),
        Step::await_work(job, COPY_SHOWS_WITHIN + Duration::from_secs(1)).named("copy_found"),
    ]
}

/// After claude copied the resumed session to the account it runs
/// under, the pane goes on in the copy: the ledger names it, read up to
/// where it ends now, since the copy holds what the old session held.
/// Its id, or None when no copy was made.
pub(super) fn follow_copy(
    next: &mut Ledger,
    copy: Option<&CopyTrace>,
    config: &Path,
) -> Option<String> {
    // `copy_found` did the looking, off the main loop
    let id = copy?.found()?;
    let path = super::super::history::claude_transcript(config, &id)?;
    let offset = std::fs::metadata(&path).map(|m| m.len()).ok()?;
    next.set(
        Agent::Claude,
        Some(Side {
            id: id.clone(),
            offset,
        }),
    );
    Some(id)
}
