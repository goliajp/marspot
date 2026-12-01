//! marspot-adapters: what is particular to each agent CLI, as pure code.
//!
//! `claude` folds Claude Code's session records (one JSON object per
//! line) into the shared `RecordFold`, tells from a record's end what
//! the session is doing (among it, waiting on an approval), and reads
//! its permission prompt and class off its screen and record, and reads
//! the same record as the conversation a remote client shows
//! (`claude::convo`).  `codex`
//! reads Codex's permission prompt.  `login` tells a pane in an agent's
//! login flow.

pub mod claude;
pub mod codex;
pub mod login;
