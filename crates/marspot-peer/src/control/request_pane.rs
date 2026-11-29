//! `pane.name`: give a pane a name of its own, or take it away.

use super::{Args, Op, Reject, bad};

/// `name` checked as a pane name.
pub(super) fn checked(name: String) -> Result<String, Reject> {
    marspot_term::pane_names::check(&name).map_err(bad)?;
    Ok(name)
}

pub(super) fn name(a: &Args) -> Result<Op, Reject> {
    let target = a.target()?;
    let name = match a.str("name")? {
        None => return Err(bad("`name` is required: the pane's new name, or \"\" to name it by its directory again")),
        Some(n) if n.is_empty() => None,
        Some(n) => Some(checked(n)?),
    };
    Ok(Op::Name { target, name })
}
