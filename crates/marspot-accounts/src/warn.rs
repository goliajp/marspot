//! Where the directory's trouble that does not stop a pick is told: a
//! file that cannot be removed, say.  The process using the crate hands
//! its own log; until it does, a line goes to stderr.

use std::sync::OnceLock;

/// A warning: what happened (a short tag) and the detail.
pub type Sink = fn(&str, &str);

static SINK: OnceLock<Sink> = OnceLock::new();

/// Send this process's warnings to `sink`; the first call wins.
pub fn set_warn(sink: Sink) {
    let _ = SINK.set(sink);
}

pub(crate) fn warn(tag: &str, detail: &str) {
    match SINK.get() {
        Some(f) => f(tag, detail),
        None => eprintln!("marspot-accounts: {tag}: {detail}"),
    }
}
