//! What the terminal shows of a tool call and of its result.
//!
//! A call is its name and one line of arguments: the command, the file
//! path, the pattern.  Never the body a call carries (an edit's old and
//! new text, a written file, a sub-agent's prompt).  A result is shown
//! as the terminal shows it: reading a file says how many lines were
//! read, an edit or a write says its first line, and anything else is
//! its text under the caps.

use marspot_agent::types::convo::{ConvoCaps, LINE_BYTES, cap_text};
use marspot_json::Value;

use super::convo_text::{one_line, strip_reminders, text_of};

/// The argument the terminal shows for each tool it knows.
const SHOWN_ARG: [(&str, &str); 12] = [
    ("Bash", "command"),
    ("Read", "file_path"),
    ("Edit", "file_path"),
    ("MultiEdit", "file_path"),
    ("Write", "file_path"),
    ("NotebookEdit", "notebook_path"),
    ("Grep", "pattern"),
    ("Glob", "pattern"),
    ("WebFetch", "url"),
    ("WebSearch", "query"),
    ("Task", "description"),
    ("Agent", "description"),
];

/// Fields that carry a body, never shown for a tool this table does not
/// know.
const BODY_KEYS: [&str; 13] = [
    "content",
    "new_string",
    "old_string",
    "edits",
    "file_text",
    "text",
    "body",
    "data",
    "prompt",
    "plan",
    "new_source",
    "old_source",
    "todos",
];

/// The one line a call shows.
pub(super) fn call_line(name: &str, input: Option<&Value>) -> String {
    let Some(Value::Obj(fields)) = input else {
        return String::new();
    };
    if let Some((_, key)) = SHOWN_ARG.iter().find(|(n, _)| *n == name) {
        return input
            .and_then(|i| i.str_at(key))
            .map(one_line)
            .unwrap_or_default();
    }
    if name == "TodoWrite" {
        return String::new();
    }
    fields
        .iter()
        .filter(|(k, _)| !BODY_KEYS.contains(&k.as_str()))
        .find_map(|(_, v)| {
            v.str()
                .filter(|s| s.len() <= LINE_BYTES && !s.contains('\n'))
        })
        .map(str::to_string)
        .unwrap_or_default()
}

/// A result's text as shown, whether it was cut, and its full length.
/// A failed call shows its error whatever the tool.
pub(super) fn result_text(
    tool: &str,
    failed: bool,
    content: Option<&Value>,
    caps: &ConvoCaps,
) -> (String, bool, u64) {
    let raw = strip_reminders(&text_of(content));
    match tool {
        _ if failed => cap_text(&raw, caps.result_bytes, caps.result_lines),
        "Read" => (format!("Read {} lines", raw.lines().count()), false, 0),
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => (one_line(&raw), false, 0),
        _ => cap_text(&raw, caps.result_bytes, caps.result_lines),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Value {
        marspot_json::parse(s).unwrap()
    }

    #[test]
    fn convo_calls_show_one_argument_and_never_a_body() {
        let edit = v(r#"{"file_path":"/w/a.rs","old_string":"OLD","new_string":"NEW"}"#);
        assert_eq!(call_line("Edit", Some(&edit)), "/w/a.rs");
        let bash = v(r#"{"command":"cargo test\n  --all","description":"run"}"#);
        assert_eq!(call_line("Bash", Some(&bash)), "cargo test");
        let mcp = v(r#"{"content":"BODY","title":"a note"}"#);
        assert_eq!(call_line("mcp__notes__save", Some(&mcp)), "a note");
        assert_eq!(call_line("TodoWrite", Some(&v(r#"{"todos":"x"}"#))), "");
        assert_eq!(call_line("Read", None), "");
    }

    #[test]
    fn convo_results_of_reads_and_edits_show_no_file_content() {
        let read = v(r#""     1\tSECRET\n     2\tline\n""#);
        assert_eq!(
            result_text("Read", false, Some(&read), &ConvoCaps::DEFAULT).0,
            "Read 2 lines"
        );
        let missing = Value::Str("File does not exist.".into());
        assert_eq!(
            result_text("Read", true, Some(&missing), &ConvoCaps::DEFAULT).0,
            "File does not exist."
        );
        let edit = v(r#""The file /w/a.rs has been updated. Here's the result:\n  1 SECRET""#);
        let (t, cut, _) = result_text("Edit", false, Some(&edit), &ConvoCaps::DEFAULT);
        assert_eq!(
            (t.as_str(), cut),
            (
                "The file /w/a.rs has been updated. Here's the result:",
                false
            )
        );
        let many: String = (0..50).map(|i| format!("{i}\n")).collect();
        let (t, cut, full) = result_text(
            "Bash",
            false,
            Some(&Value::Str(many.clone())),
            &ConvoCaps::DEFAULT,
        );
        assert_eq!(
            (t.lines().count(), cut, full),
            (40, true, many.trim_end().len() as u64),
            "the full length is of the text without reminders and edge blanks"
        );
    }
}
