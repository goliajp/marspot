//! The message record: every message between panes, from the moment
//! marspot accepts it to its answer being read, kept as append-only
//! events and folded into the state of the messages still open.
//!
//! - `event`: the events and their one-line form.
//! - `machine`, `step`, `step_end`: the state of each open message,
//!   and the pure decision of which events an observation writes.
//! - `book`: the state and its record, stepped and written together.
//! - `log`, `store`, `snapshot`: the record on disk, how much of it is
//!   kept, and the snapshot a start replays from.
//! - `run`, `daemon`, `control`, `watch`: the message process that owns
//!   the record, its control socket, and its watch on the shell.

pub mod book;
pub mod control;
pub mod daemon;
pub mod event;
pub mod log;
pub mod machine;
pub mod run;
mod snapshot;
pub mod step;
mod step_end;
pub mod store;
#[cfg(target_os = "macos")]
mod watch;

#[cfg(test)]
mod log_tests;
#[cfg(test)]
mod machine_tests;
