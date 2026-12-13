//! What the target agent shows before the handover is typed into it:
//! claude's questions answered as an account switch answers them, and
//! nothing typed into any agent that is not at its input box.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use marspot_peer::control::AgentKind;

use super::super::ledger::{Ledger, Side};
use super::super::transcript::Agent;
use super::Leaving;
use crate::plugins::claudecode::{self, CopyTrace, HandoffStart};
use crate::plugins::helpers::dialogs::{Look, account_question, look};
use crate::plugins::pty_op::{PtyOp, Step};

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
/// judged by `copy`.
pub(super) fn arm_claude(op: PtyOp, start: HandoffStart, copy: Option<CopyTrace>) -> PtyOp {
    claudecode::arm_handoff(op, start, copy)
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
    let id = copy?.copied()?;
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
