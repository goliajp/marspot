//! Who leaves an account running short, who stays, and where each one
//! goes (`drive::leave`).

pub(in crate::plugins) use marspot_agent::sched::drive::leave::{Part, Plan, RECOVERED_H, TARGET_H, Taking, plan};

#[cfg(test)]
#[path = "leave_plan_tests.rs"]
mod tests;
