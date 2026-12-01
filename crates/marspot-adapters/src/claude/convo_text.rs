//! The text in Claude's user slot, sorted by who wrote it.
//!
//! The user slot holds what the user typed, and also what the harness
//! put there: `<system-reminder>` blocks, a slash command's name and
//! output, a shell-mode command and its output, the note that a request
//! was interrupted.  Reminders are never shown; the rest is shown the
//! way the terminal shows it.

use marspot_agent::types::convo::LINE_BYTES;
use marspot_json::Value;

/// A content field's text: a plain string, or its text blocks joined;
/// an image is a placeholder.  Tool results are not text here.
pub(super) fn text_of(content: Option<&Value>) -> String {
    match content {
        Some(Value::Str(s)) => s.clone(),
        Some(Value::Arr(blocks)) => blocks
            .iter()
            .filter_map(|b| match b.str_at("type")? {
                "text" => b.str_at("text").map(str::to_string),
                "image" => Some("[image]".to_string()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

pub(super) fn strip_reminders(s: &str) -> String {
    const OPEN: &str = "<system-reminder>";
    const CLOSE: &str = "</system-reminder>";
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find(OPEN) {
        out.push_str(&rest[..i]);
        rest = match rest[i..].find(CLOSE) {
            Some(j) => &rest[i + j + CLOSE.len()..],
            None => "",
        };
    }
    out.push_str(rest);
    out.trim().to_string()
}

/// The first non-empty line, trimmed, cut on a character boundary.
pub(super) fn one_line(s: &str) -> String {
    let line = s
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let mut end = line.len().min(LINE_BYTES);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    line[..end].to_string()
}

fn between<'a>(s: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = s.find(&open)? + open.len();
    let end = s[start..].find(&close).map_or(s.len(), |e| start + e);
    Some(s[start..end].trim())
}

/// What one typed entry in the user slot is.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Typed {
    Said(String),
    /// Output the terminal shows as a result: a command's, a shell
    /// line's.
    Output(String),
    Notice(String),
    Nothing,
}

pub(super) fn typed(raw: &str) -> Typed {
    let s = strip_reminders(raw);
    if s.is_empty() {
        return Typed::Nothing;
    }
    if let Some(name) = between(&s, "command-name") {
        let args = between(&s, "command-args").unwrap_or("");
        return Typed::Said(if args.is_empty() {
            name.to_string()
        } else {
            format!("{name} {args}")
        });
    }
    if let Some(out) = between(&s, "local-command-stdout") {
        return if out.is_empty() {
            Typed::Nothing
        } else {
            Typed::Output(out.to_string())
        };
    }
    if let Some(cmd) = between(&s, "bash-input") {
        return Typed::Said(format!("!{cmd}"));
    }
    if s.contains("<bash-stdout>") || s.contains("<bash-stderr>") {
        let parts = [between(&s, "bash-stdout"), between(&s, "bash-stderr")];
        let out: Vec<&str> = parts
            .into_iter()
            .flatten()
            .filter(|p| !p.is_empty())
            .collect();
        return Typed::Output(out.join("\n"));
    }
    if s.starts_with("[Request interrupted by user") {
        return Typed::Notice(one_line(&s));
    }
    Typed::Said(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn convo_user_slot_is_sorted_by_who_wrote_it() {
        assert_eq!(
            typed("fix it<system-reminder>HIDDEN</system-reminder>"),
            Typed::Said("fix it".into())
        );
        assert_eq!(
            typed("<system-reminder>HIDDEN</system-reminder>"),
            Typed::Nothing
        );
        let cmd = "<command-name>/model</command-name>\n<command-message>model</command-message>\n<command-args>opus</command-args>";
        assert_eq!(typed(cmd), Typed::Said("/model opus".into()));
        assert_eq!(
            typed("<local-command-stdout>Set model</local-command-stdout>"),
            Typed::Output("Set model".into())
        );
        assert_eq!(
            typed("<local-command-stdout></local-command-stdout>"),
            Typed::Nothing
        );
        assert_eq!(
            typed("<bash-input>ls</bash-input>"),
            Typed::Said("!ls".into())
        );
        assert_eq!(
            typed("<bash-stdout>a</bash-stdout><bash-stderr></bash-stderr>"),
            Typed::Output("a".into())
        );
        assert_eq!(
            typed("[Request interrupted by user]"),
            Typed::Notice("[Request interrupted by user]".into())
        );
        assert_eq!(one_line("\n  first \nsecond"), "first");
    }
}
