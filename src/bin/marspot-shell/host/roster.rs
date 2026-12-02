//! Where the services meet the adapters that serve them: the one place
//! that names each agent's piece of a generic service.

use crate::agentsvc::convo::Locate;

/// What each agent's adapter says a pane's conversation is, asked in
/// turn; the first that knows the pane answers.
pub(crate) const CONVO_SOURCES: &[Locate] = &[crate::plugins::claudecode::convo_source];
