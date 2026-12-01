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

pub mod book;
pub mod event;
pub mod log;
pub mod machine;
mod snapshot;
pub mod step;
mod step_end;
pub mod store;

#[cfg(test)]
mod log_tests;
#[cfg(test)]
mod machine_tests;
