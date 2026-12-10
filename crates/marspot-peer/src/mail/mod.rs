//! The message record: every message between panes, from the moment
//! marspot accepts it to its answer being read, kept as append-only
//! events and folded into the state of the messages still open.
//!
//! - `event`: the events and their one-line form.
//! - `machine`, `step`, `step_end`, `reply`: the state of each open
//!   message, the pure decision of which events an observation writes,
//!   and which message answers which.
//! - `book`: the state and its record, stepped and written together.
//! - `log`, `pack`, `store`, `snapshot`: the record on disk, the file
//!   a day's texts are appended to, how much of it is kept, and the
//!   snapshot a start replays from.
//! - `run`, `daemon`, `control`, `watch`: the message process that owns
//!   the record, its control socket, and its watch on the shell.
//! - `side`, `relays`, `forward`, `post`, `pane_box`, `rewrite`,
//!   `budget`: what it does beside the record: the inboxes it keeps
//!   across the shell's updates, the pane addresses it serves, and the
//!   bytes it holds for both.
//! - `asked`: what a sending pane is told of its messages.
//! - `drop_off`: a message for a pane whose address nobody takes
//!   connections on, put into the record all the same.
//! - `sender`: which pane a message's sender is in, as it goes into the
//!   record.

pub mod asked;
mod backoff;
pub mod book;
pub mod budget;
pub mod control;
pub mod courier;
pub mod daemon;
pub mod drop_off;
pub mod event;
pub mod forward;
pub mod hold;
pub mod letter;
pub mod log;
pub mod machine;
mod pack;
mod outbox;
pub mod pane_box;
mod phase;
pub mod post;
pub mod relays;
mod reply;
pub use reply::Replying;
pub mod report;
pub mod rewrite;
pub mod run;
mod sender;
pub mod side;
mod snapshot;
pub mod step;
mod step_end;
pub mod store;
pub mod turns;
#[cfg(target_os = "macos")]
pub(crate) mod watch;

#[cfg(test)]
mod log_tests;
#[cfg(test)]
mod pack_tests;
#[cfg(test)]
mod log_reply_tests;
#[cfg(test)]
mod machine_tests;
#[cfg(test)]
mod closed_reply_tests;
#[cfg(test)]
mod hold_tests;
#[cfg(test)]
mod own_sender_tests;
#[cfg(test)]
mod pane_ended_tests;
#[cfg(test)]
mod reply_limits_tests;
#[cfg(test)]
mod reply_tests;
#[cfg(test)]
mod reply_unread_tests;
#[cfg(test)]
mod silent_tests;
