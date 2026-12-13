//! What the target agent shows before the handover is typed into it:
//! nothing is typed into an agent that is not at its input box.

use std::path::PathBuf;
use std::sync::Arc;

use marspot_peer::control::AgentKind;

use super::super::transcript::Agent;
use crate::plugins::helpers::dialogs::{Look, account_question, look};
use crate::plugins::pty_op::Step;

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
    let Some(screen) = screen else { return "its screen could not be read".into() };
    match look(kind(to), screen, None) {
        Look::Ask(d) => format!("it asks the {} question", d.ask.word()),
        _ if to == Agent::Claude && account_question(screen) => "it asks which account this session continues as".into(),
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
