//! Services every agent shares, on the shell side: each one reaches an
//! agent only through what the caller hands it, never by name.

pub(crate) mod accounts;
// read by the control socket's convo ops, which come next
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) mod convo;
pub(crate) mod install;
pub(crate) mod looks;
pub(crate) mod sched;
