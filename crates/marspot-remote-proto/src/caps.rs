//! How much of each kind of text a message may carry.
//!
//! The caps hold when a message is encoded, whatever the producer did:
//! a remote client never receives more than these, and a message cut
//! here says so (`truncated`, with the length it had).

/// How large a conversation message may be: as first sent, or when a
/// client asks for one message in full.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    Default,
    Expanded,
}

/// A user message or an answer.
pub const ANSWER_BYTES: usize = 16 * 1024;
pub const ANSWER_BYTES_EXPANDED: usize = 256 * 1024;
/// A tool's result: lines first, then bytes.
pub const RESULT_LINES: usize = 40;
pub const RESULT_BYTES: usize = 8 * 1024;
pub const RESULT_BYTES_EXPANDED: usize = 64 * 1024;
/// A tool call's summary and a notice: the one line the terminal shows.
pub const LINE_BYTES: usize = 512;
/// Messages in one page, one snapshot.
pub const PAGE: usize = 50;
/// Messages in one delta frame: the size of a collection's change ring.
pub const DELTA_MSGS: usize = 1024;
/// A pane's name and title.
pub const LABEL_BYTES: usize = 256;
pub const BADGES: usize = 8;
pub const BADGE_BYTES: usize = 64;
/// Rows in one pane snapshot; well above the session cap.
pub const PANES: usize = 256;
pub const SESSION_ID_BYTES: usize = 128;
pub const TOOL_NAME_BYTES: usize = 128;

/// `s` cut to at most `max` bytes on a character boundary.
pub fn cut_bytes(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// `s` cut to its first `lines` lines (without the last newline).
pub fn cut_lines(s: &str, lines: usize) -> &str {
    match s.match_indices('\n').nth(lines.saturating_sub(1)) {
        Some((i, _)) if lines > 0 => &s[..i],
        Some(_) => "",
        None => s,
    }
}

/// `s` as its first line only.
pub fn first_line(s: &str) -> &str {
    s.split('\n').next().unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_keep_characters_whole_and_count_lines() {
        assert_eq!(cut_bytes("héllo", 2), "h");
        assert_eq!(cut_bytes("héllo", 3), "hé");
        assert_eq!(cut_bytes("abc", 9), "abc");
        assert_eq!(cut_lines("a\nb\nc\n", 2), "a\nb");
        assert_eq!(cut_lines("a\nb", 2), "a\nb");
        assert_eq!(cut_lines("a\nb", 0), "");
        assert_eq!(first_line("x\ny"), "x");
    }
}
