//! How much of each Claude account is used, read the way the CLI's own
//! `/usage` screen reads it.
//!
//! - [`dirs`]: the config directories accounts are logged in at.
//! - [`login`]: a directory's login, from the keychain or the file the
//!   CLI writes; read, never refreshed, never printed.
//! - [`endpoint`]: one GET per account through [`http`], and what the
//!   answer says; [`waits`] keeps an account the endpoint refused away
//!   until it said.
//! - [`auth`]: when a refused login counts as gone.
//! - [`reading`]: what one read found.
//! - [`shared`]: the readings of the accounts directory every marspot
//!   process shares, read by whichever process takes them up first.
//!
//! Everything here may take seconds (the keychain, curl): call it off
//! any thread that has to answer quickly.

pub mod auth;
pub mod bounded;
pub mod dirs;
pub mod endpoint;
pub mod http;
pub mod login;
pub mod reading;
mod seams;
pub mod shared;
pub mod waits;

#[cfg(any(test, feature = "seams"))]
pub use seams::arm_process;
