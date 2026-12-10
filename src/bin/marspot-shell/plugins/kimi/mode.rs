//! The permission mode a kimi moved to another account starts in.
//!
//! kimi has three: `manual` asks before every action, `yolo` ("ask
//! when needed") only before a risky one, `auto` never.  A session
//! records each change as `permission.set_mode` in its record, and
//! with none recorded it is in manual.  Plan mode is apart from them,
//! `plan_mode.enter` and `plan_mode.exit` / `plan_mode.cancel`.
//!
//! A new session takes `--auto`, `--yolo` and `--plan` over anything
//! its home's `config.toml` says; without a flag it takes the file's
//! `default_permission_mode`, and manual when the file names none.  A
//! resumed session keeps the mode its own record last set, the file's
//! default when it recorded none, and also takes the flags over it.
//! A new session records the mode it starts in, manual included, but
//! older builds recorded only a change, and a session stopped while it
//! started can end before the line: a record with none is that home's
//! default when resumed, and a running pane with none is taken as
//! manual, its home's file possibly changed since it started.
//!
//! So a pane in auto or yolo is started with its flag, and one in plan
//! mode with `--plan`.  kimi has no flag for manual, and no way to name
//! a configuration file or override a key for one start, so a pane in
//! manual goes only where kimi would start in manual anyway.  Anywhere
//! else the move is refused: typing `/permission` into the new kimi and
//! picking from its menu could not be checked to have taken before the
//! handoff is typed, and a handoff read in auto runs unasked.

use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use super::config::{string, table, value};

/// The modes by how much they ask, most first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Ask {
    Manual,
    Yolo,
    Auto,
}

impl Ask {
    fn named(s: &str) -> Option<Ask> {
        match s {
            "manual" => Some(Ask::Manual),
            "yolo" => Some(Ask::Yolo),
            "auto" => Some(Ask::Auto),
            _ => None,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Ask::Manual => "manual",
            Ask::Yolo => "yolo",
            Ask::Auto => "auto",
        }
    }
}

/// What a session's record last set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Recorded {
    /// None when it never set one, or set one this does not know.
    pub ask: Option<Ask>,
    /// The last mode it set is not one this knows.
    pub strange: bool,
    pub plan: bool,
    /// No record was read, and why: the mode is not known at all.
    pub unknown: Option<&'static str>,
}

/// A record larger than this is not read: its mode is not known.
const RECORD_CAP: u64 = 256 << 20;
/// A mode line is a hundred bytes; a longer line is skipped unread,
/// unless it starts as one, which leaves the mode not known.
const LINE_CAP: usize = 64 << 10;

/// Read every line of a record: the mode is set once, near the start,
/// and the tail the badge reads has long lost it.  Done once per pane
/// and change of the file (`keep.rs`), and a line is parsed only when its type is
/// one of these.  None when it cannot be read or is past the bounds.
pub(super) fn recorded(wire: &Path) -> Option<Recorded> {
    recorded_within(wire, RECORD_CAP, LINE_CAP)
}

pub(super) fn recorded_within(wire: &Path, file_cap: u64, line_cap: usize) -> Option<Recorded> {
    let f = std::fs::File::open(wire).ok()?;
    if f.metadata().ok()?.len() > file_cap {
        return None;
    }
    let mut r = BufReader::new(f);
    let (mut out, mut line, mut total) = (Recorded::default(), Vec::new(), 0u64);
    let ours = |l: &[u8]| l.starts_with(br#"{"type":"permission.set_mode""#) || l.starts_with(br#"{"type":"plan_mode."#);
    loop {
        line.clear();
        let n = (&mut r).take(line_cap as u64 + 1).read_until(b'\n', &mut line).ok()?;
        if n == 0 {
            return Some(out);
        }
        total += n as u64;
        if line.len() > line_cap && line.last() != Some(&b'\n') {
            if ours(&line) {
                return None;
            }
            // the rest of the line, never held
            loop {
                let buf = r.fill_buf().ok()?;
                if buf.is_empty() {
                    return Some(out);
                }
                let (used, end) = match buf.iter().position(|b| *b == b'\n') {
                    Some(i) => (i + 1, true),
                    None => (buf.len(), false),
                };
                r.consume(used);
                total += used as u64;
                if end {
                    break;
                }
            }
        } else if ours(&line) {
            take(&mut out, &String::from_utf8_lossy(&line));
        }
        // the file grew while it was read
        if total > file_cap {
            return None;
        }
    }
}

/// `text`, a whole record, read as [`recorded`] reads a file.
#[cfg(test)]
pub(super) fn recorded_in(text: &str) -> Recorded {
    let mut out = Recorded::default();
    text.lines().for_each(|l| take(&mut out, l));
    out
}

fn take(out: &mut Recorded, line: &str) {
    use super::session::typed;
    let main = |v: &marspot_peer::json::Value| v.str_at("agentId").is_none_or(|a| a == "main");
    if let Some(v) = typed(line, "permission.set_mode").filter(main) {
        out.ask = v.str_at("mode").and_then(Ask::named);
        out.strange = out.ask.is_none();
    } else if typed(line, "plan_mode.enter").filter(main).is_some() {
        out.plan = true;
    } else if typed(line, "plan_mode.exit").or_else(|| typed(line, "plan_mode.cancel")).filter(main).is_some() {
        out.plan = false;
    }
}

/// The mode a new session under a home whose `config.toml` is `text`
/// starts in with no flag; None when the file says it in a way this
/// cannot read.  `text` None: there is no file.
pub(super) fn home_default(text: Option<&str>) -> Option<Ask> {
    let Some(text) = text else { return Some(Ask::Manual) };
    // older builds kept `yolo = true`; which of the two wins is not ours to tell
    if value(table(text, ""), "yolo").is_some_and(|v| v != "false") {
        return None;
    }
    match value(table(text, ""), "default_permission_mode") {
        None => Some(Ask::Manual),
        Some(v) => string(v).and_then(Ask::named),
    }
}

/// The flags a kimi is started with to keep `source`, the mode of the
/// session it takes over from, where it would start in `there` with no
/// flag (None: not known).  Err: the reason it cannot be kept.
pub(super) fn flags(source: Recorded, there: Option<Ask>) -> Result<Vec<&'static str>, String> {
    let mut out = Vec::new();
    // a mode this does not know is kept only as manual, which asks most
    match source.ask.unwrap_or(Ask::Manual) {
        Ask::Auto => out.push("--auto"),
        Ask::Yolo => out.push("--yolo"),
        Ask::Manual => match (there, source.unknown) {
            (Some(Ask::Manual), _) => {}
            (Some(m), Some(why)) => return Err(format!("{why}, so its permission mode is not; kimi here would start in {} mode, and kimi has no flag to start in manual", m.word())),
            (None, Some(why)) => return Err(format!("{why}, so its permission mode is not; which mode kimi here would start in could not be read either")),
            (Some(m), None) => return Err(format!("kimi would start there in {} mode, which asks less than this pane's mode, {}, and kimi has no flag to start in manual", m.word(), source_word(source))),
            (None, None) => return Err(format!("kimi there may start in a mode asking less than this pane's mode, {}: which one could not be read, and kimi has no flag to start in manual", source_word(source))),
        },
    }
    if source.plan {
        out.push("--plan");
    }
    Ok(out)
}

/// How a source taken as manual is named on the card.
fn source_word(source: Recorded) -> &'static str {
    match source {
        Recorded { ask: Some(_), .. } => "manual",
        Recorded { strange: true, .. } => "one not known here (taken as manual)",
        _ => "manual (none recorded)",
    }
}

/// What a kimi started in `home` on session `resume`, or on a new one,
/// is in before any flag.
pub(super) fn there(home: &Path, resume: Option<&str>) -> Option<Ask> {
    let default = || match std::fs::read_to_string(home.join("config.toml")) {
        Ok(text) => home_default(Some(&text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => home_default(None),
        Err(_) => None,
    };
    let Some(id) = resume else { return default() };
    // a session whose record cannot be read keeps a mode not known here
    let own = super::session::wire_of(home, id).and_then(|w| recorded(&w))?;
    match own {
        Recorded { strange: true, .. } => None,
        Recorded { ask: Some(a), .. } => Some(a),
        Recorded { ask: None, .. } => default(),
    }
}

#[cfg(test)]
#[path = "mode_tests.rs"]
mod tests;
