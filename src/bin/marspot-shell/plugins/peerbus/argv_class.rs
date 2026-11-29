//! The permission class a command line starts an agent in, read the way
//! the peer bus reads a running session's: a helper started with these
//! flags is reported in the class read here.

use marspot_peer::envelope::Mode;
use marspot_peer::json::Value;

/// A codex command line's class; None when a profile it selects decides,
/// which this side cannot read.  Approvals or a sandbox it leaves unsaid
/// come from the account's config.
pub(crate) fn codex(argv: &[String]) -> Option<Mode> {
    let o = super::bind::argv_override(argv);
    if o.opaque {
        return None;
    }
    Some(super::bind::class_of(o.approval.map(Value::from).as_ref(), o.sandbox.map(Value::from).as_ref()))
}

/// Whether a codex command line says its approvals and its sandbox.
pub(crate) fn codex_says(argv: &[String]) -> (bool, bool) {
    let o = super::bind::argv_override(argv);
    (o.approval.is_some(), o.sandbox.is_some())
}

/// A gemini command line's class.
pub(crate) fn gemini(argv: &[String]) -> Mode {
    super::gemini_bind::class_of(argv)
}
