//! What an agent's hook tells marspot's message process about the
//! session it runs in: that a turn is under way and which messages it
//! took up, and that it ended with what text (`mail::turns`).  The hook
//! finds its pane by the session's pid in the pane table; a session in
//! no pane served by a message process reports nothing.

use std::path::Path;

use crate::envelope::Mode;
use crate::json::{Value, obj};
use crate::mail::report;
use crate::panes;

/// One report from a hook.
pub struct Turn<'a> {
    /// The pid the session's registry record is under.
    pub pid: i32,
    pub session: &'a str,
    pub end: bool,
    pub ids: Vec<String>,
    pub transcript: Option<&'a str>,
    pub text: Option<&'a str>,
    pub mode: Option<Mode>,
}

/// Report `t`; the ids the message process took as started, None when
/// nothing was reported or no answer came.
pub fn turn(t: &Turn<'_>) -> Option<Vec<String>> {
    let (pane, owner) = panes::served(t.pid)?;
    let addr = pane.address.as_deref()?;
    let mut req = obj([
        ("op", "turn".into()),
        ("pane", format!("uds:{addr}").into()),
        ("session", t.session.into()),
        ("event", if t.end { "end" } else { "seen" }.into()),
        ("ids", Value::Arr(t.ids.iter().map(|i| i.as_str().into()).collect())),
        ("name", pane.target().full_name().into()),
    ]);
    if let Some(p) = t.transcript {
        req.set("transcript", p.into());
    }
    if let Some(text) = t.text {
        req.set("text", text.into());
    }
    if let Some(m) = t.mode {
        req.set("mode", m.as_str().into());
    }
    let answer = report::send(&panes::mail_dir(&owner), &req.to_json())?;
    Some(answer.get("ids").map_or(&[][..], Value::arr).iter().filter_map(|i| i.str().map(str::to_string)).collect())
}

/// The message process's directory for the session `pid`'s marspot.
pub fn mail_dir_of(pid: i32) -> Option<std::path::PathBuf> {
    panes::served(pid).map(|(_, owner)| panes::mail_dir(&owner))
}

/// Whether `path` names a transcript a hook may hand on: absolute, a
/// `.jsonl` file.
pub fn is_transcript(path: &str) -> bool {
    Path::new(path).is_absolute() && path.ends_with(".jsonl") && !path.contains('\n')
}
