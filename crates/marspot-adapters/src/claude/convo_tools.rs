//! What the terminal shows of a tool call and of its result.
//!
//! A call is its name and one line of arguments: the command, the file
//! path, the pattern.  Never the body a call carries (an edit's old and
//! new text, a written file, a sub-agent's prompt).  A result is shown
//! as the terminal's collapsed view shows it, never text the terminal
//! keeps folded away: reading a file says how many lines were read, an
//! edit or a write says one line (an error included, which can quote
//! the text it looked for), a search says how many lines or files it
//! found, a sub-agent says it is done, a fetch says what it received,
//! an MCP tool shows its first lines, and anything else (a command's
//! output) is its text under the caps.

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

/// What an MCP tool's result shows before it is expanded.
const MCP_LINES: usize = 3;

/// A result's text as shown, whether it was cut, and its full length.
/// `meta` is the record's `toolUseResult`, which holds the numbers the
/// terminal prints for a sub-agent or a fetch.  A failed call shows its
/// error under the caps, except a change's, which can quote its body.
pub(super) fn result_text(
    tool: &str,
    failed: bool,
    content: Option<&Value>,
    meta: Option<&Value>,
    caps: &ConvoCaps,
) -> (String, bool, u64) {
    let raw = strip_reminders(&text_of(content));
    let line = |s: String| (s, false, 0);
    match tool {
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => line(change_line(&raw)),
        _ if failed => cap_text(&raw, caps.result_bytes, caps.result_lines),
        "Read" => line(format!("Read {} lines", raw.lines().count())),
        "Grep" => line(grep_line(&raw)),
        "Task" | "Agent" => line(match meta.and_then(|m| m.get("totalToolUseCount")?.i64()) {
            Some(n) => format!("Done ({n} tool uses)"),
            None => "Done".into(),
        }),
        "WebFetch" => line(fetch_line(meta)),
        _ if tool.starts_with("mcp__") => {
            let lines = caps.result_lines.map(|n| n.min(MCP_LINES));
            cap_text(&raw, caps.result_bytes, lines)
        }
        _ => cap_text(&raw, caps.result_bytes, caps.result_lines),
    }
}

/// One line of a change's result.  A failed edit's error quotes the
/// text it looked for after `String:`; nothing from there on is shown.
fn change_line(raw: &str) -> String {
    let head = raw.find("String:").map_or(raw, |i| &raw[..i]);
    let head = head
        .replace("<tool_use_error>", "")
        .replace("</tool_use_error>", "");
    one_line(&head)
}

/// A search's count: its own header when it has one (`Found 3 files`,
/// `No matches found`), else the number of matching lines.
fn grep_line(raw: &str) -> String {
    let first = one_line(raw);
    if first.is_empty() || first.starts_with("Found ") || first.starts_with("No ") {
        return first;
    }
    let n = raw.lines().filter(|l| !l.trim().is_empty()).count();
    format!("Found {n} lines")
}

/// The terminal's `Received 1.2KB (200 OK)`, from the fetch's numbers.
fn fetch_line(meta: Option<&Value>) -> String {
    let Some(bytes) = meta.and_then(|m| m.get("bytes")?.i64()) else {
        return "Received".into();
    };
    let size = format!("{:.1}KB", bytes as f64 / 1024.0);
    match meta.and_then(|m| m.get("code")?.i64()) {
        Some(code) => format!("Received {size} ({code})"),
        None => format!("Received {size}"),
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
            result_text("Read", false, Some(&read), None, &ConvoCaps::DEFAULT).0,
            "Read 2 lines"
        );
        let missing = Value::Str("File does not exist.".into());
        assert_eq!(
            result_text("Read", true, Some(&missing), None, &ConvoCaps::DEFAULT).0,
            "File does not exist."
        );
        let edit = v(r#""The file /w/a.rs has been updated. Here's the result:\n  1 SECRET""#);
        let (t, cut, _) = result_text("Edit", false, Some(&edit), None, &ConvoCaps::DEFAULT);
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
            None,
            &ConvoCaps::DEFAULT,
        );
        assert_eq!(
            (t.lines().count(), cut, full),
            (40, true, many.trim_end().len() as u64),
            "the full length is of the text without reminders and edge blanks"
        );
    }

    fn shown(tool: &str, failed: bool, content: &str, meta: Option<&Value>) -> String {
        let c = Value::Str(content.into());
        result_text(tool, failed, Some(&c), meta, &ConvoCaps::DEFAULT).0
    }

    #[test]
    fn convo_a_failed_change_shows_one_line_and_not_the_text_it_sought() {
        let not_found = "<tool_use_error>String to replace not found in file.\nString: OLD BODY\nmore</tool_use_error>";
        assert_eq!(
            shown("Edit", true, not_found, None),
            "String to replace not found in file."
        );
        let twice = "<tool_use_error>Found 2 matches of the string to replace, but replace_all is false.\nString: OLD BODY</tool_use_error>";
        assert_eq!(
            shown("MultiEdit", true, twice, None),
            "Found 2 matches of the string to replace, but replace_all is false."
        );
        for tool in ["Edit", "Write", "NotebookEdit"] {
            let t = shown(tool, true, "\nString: OLD BODY", None);
            assert!(!t.contains("OLD BODY"), "{tool}: {t}");
        }
    }

    #[test]
    fn convo_searches_agents_and_fetches_show_the_collapsed_line() {
        let lines = "src/a.rs:3:let SECRET = 1;\nsrc/b.rs:9:SECRET\n";
        assert_eq!(shown("Grep", false, lines, None), "Found 2 lines");
        let files = "Found 2 files\n/w/a.rs\n/w/b.rs";
        assert_eq!(shown("Grep", false, files, None), "Found 2 files");
        assert_eq!(
            shown("Grep", false, "No files found", None),
            "No files found"
        );

        let report = "REPORT SECRET\nall done";
        let meta = v(r#"{"totalToolUseCount":7,"totalTokens":900}"#);
        assert_eq!(
            shown("Task", false, report, Some(&meta)),
            "Done (7 tool uses)"
        );
        assert_eq!(shown("Agent", false, report, None), "Done");

        let fetch = v(r#"{"bytes":2048,"code":200,"result":"PAGE"}"#);
        assert_eq!(
            shown("WebFetch", false, "PAGE SECRET", Some(&fetch)),
            "Received 2.0KB (200)"
        );
        assert_eq!(shown("WebFetch", false, "PAGE SECRET", None), "Received");
    }

    #[test]
    fn convo_an_mcp_result_shows_its_first_lines_until_expanded() {
        let page: String = (0..10).map(|i| format!("line {i}\n")).collect();
        let c = Value::Str(page.clone());
        let (t, cut, _) = result_text(
            "mcp__docs__read",
            false,
            Some(&c),
            None,
            &ConvoCaps::DEFAULT,
        );
        assert_eq!((t.as_str(), cut), ("line 0\nline 1\nline 2", true));
        let (t, cut, _) = result_text(
            "mcp__docs__read",
            false,
            Some(&c),
            None,
            &ConvoCaps::EXPANDED,
        );
        assert_eq!((t.lines().count(), cut), (10, false));
    }
}
