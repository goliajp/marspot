//! Services every agent shares, on the shell side: each one reaches an
//! agent only through what the caller hands it, never by name.

pub(crate) mod accounts;
pub(crate) mod convo;
pub(crate) mod install;
pub(crate) mod looks;
pub(crate) mod sched;
