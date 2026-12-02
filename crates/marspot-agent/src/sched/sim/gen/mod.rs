//! The generated load: a model fitted from a collected trace, by
//! project, and a generator that draws worlds from it as trace lines.
//!
//! `fit` takes a trace's text and fits, per agent and project: pane
//! births per hour of the week (thin cells merged into their day part),
//! turn, rest and pane lengths as recorded (no fitted shape), points per
//! busy hour by the pane's main class and the Fable share φ per pane,
//! context growth and compaction lengths, the chance someone is at a
//! pane by hour of the day, and helper starts per busy hour with their
//! lifetimes and models.  `generate` draws a world's weeks from it with
//! one stream per (world, seed, stream name), so the same arguments give
//! the same lines.  `check` sets 20 seeds of the generated load against
//! the trace itself over the same span.

pub mod check;
pub mod emit;
pub mod fit;
pub mod fit_more;
pub mod generate;
pub mod life;
pub mod line;
pub mod panes;
pub mod resets;
pub mod rng;
pub mod sample;

pub use check::{Row, check, table};
pub use fit::{Fit, fit};
pub use generate::{generate, generate_span};

#[cfg(test)]
mod tests;
#[cfg(test)]
mod class_seat_tests;
