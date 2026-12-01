//! A session's conversation as a remote client reads it: what the
//! terminal shows of each turn, one message at a time.
//!
//! An adapter folds the bytes appended to a session's record into
//! messages (`ConvoSink`), moving a `ConvoFold` forward the way a
//! record fold moves a `RecordFold`: whole lines only, `at` just past
//! the last line taken.  A message's `seq` is made from the offset of
//! the line it came from, so it only grows, it is the same however far
//! back reading started, and it says where to read the message again
//! to show it in full.

use std::collections::VecDeque;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConvoRole {
    User,
    Assistant,
    /// The tool's name and the one line of arguments the terminal shows.
    ToolCall,
    ToolResult,
    /// A system event: compaction, a background task reporting, a
    /// command's output, a folded thinking block.
    Notice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallStatus {
    Running,
    Done,
    Failed,
    Refused,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvoMsg {
    pub seq: u64,
    pub role: ConvoRole,
    /// Unix seconds; 0 when the record had no time.
    pub at: u64,
    pub text: String,
    pub tool: String,
    pub call_id: String,
    pub status: Option<CallStatus>,
    pub truncated: bool,
    /// The text's length before it was cut; 0 when it was not.
    pub full_len: u64,
}

pub trait ConvoSink {
    fn message(&mut self, m: ConvoMsg);
    /// The tool call at `seq` changed status.
    fn status(&mut self, seq: u64, s: CallStatus);
}

/// How much text a message keeps: as first shown, or in full when one
/// message is asked for again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConvoCaps {
    pub answer_bytes: usize,
    /// `None`: no line cap.
    pub result_lines: Option<usize>,
    pub result_bytes: usize,
}

impl ConvoCaps {
    pub const DEFAULT: ConvoCaps = ConvoCaps {
        answer_bytes: 16 * 1024,
        result_lines: Some(40),
        result_bytes: 8 * 1024,
    };
    pub const EXPANDED: ConvoCaps = ConvoCaps {
        answer_bytes: 256 * 1024,
        result_lines: None,
        result_bytes: 64 * 1024,
    };
}

/// A tool call's summary and a notice: one line, at most this long.
pub const LINE_BYTES: usize = 512;

const BLOCK_BITS: u32 = 20;

/// Blocks of one record a fold numbers; a record with more is shown as
/// a single notice, so no two of its blocks share a `seq`.
pub const MAX_BLOCKS: usize = 1 << BLOCK_BITS;

/// The `seq` of block `block` of the line starting at `line_at`.
/// Offsets up to 16 TiB fit beside the block number.
pub fn seq_of(line_at: u64, block: usize) -> u64 {
    assert!(
        block < MAX_BLOCKS && line_at >> (64 - BLOCK_BITS) == 0,
        "seq_of({line_at}, {block}) does not fit"
    );
    (line_at << BLOCK_BITS) | block as u64
}

/// The offset of the line message `seq` came from.
pub fn line_of(seq: u64) -> u64 {
    seq >> BLOCK_BITS
}

/// `text` cut to `max_bytes` (on a character boundary) and, when given,
/// to its first `max_lines` lines; whether it was cut and its length
/// before.
pub fn cap_text(text: &str, max_bytes: usize, max_lines: Option<usize>) -> (String, bool, u64) {
    let body = text.trim_end_matches('\n');
    let mut end = body.len();
    if let Some(n) = max_lines.filter(|n| *n > 0)
        && let Some((i, _)) = body.match_indices('\n').nth(n - 1)
    {
        end = i;
    }
    let mut end = end.min(max_bytes);
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    let cut = end < body.len();
    (
        body[..end].to_string(),
        cut,
        if cut { text.len() as u64 } else { 0 },
    )
}

/// A tool call waiting for its result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenCall {
    pub id: String,
    pub seq: u64,
    pub tool: String,
}

/// Calls waiting at once; past this the oldest is forgotten and its
/// result, if it comes, is shown without changing the call's status.
pub const OPEN_CALLS: usize = 64;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConvoFold {
    pub at: u64,
    pub mid_record: bool,
    calls: VecDeque<OpenCall>,
}

impl ConvoFold {
    pub fn from_start() -> ConvoFold {
        ConvoFold::default()
    }

    /// Reading from `at`, which may fall inside a line; that line is
    /// skipped unless `at` is 0.
    pub fn from(at: u64) -> ConvoFold {
        ConvoFold {
            at,
            mid_record: at != 0,
            calls: VecDeque::new(),
        }
    }

    /// Reading from `at`, known to start a line (a message's `line_of`).
    pub fn from_boundary(at: u64) -> ConvoFold {
        ConvoFold {
            at,
            mid_record: false,
            calls: VecDeque::new(),
        }
    }

    pub fn open_call(&mut self, call: OpenCall) {
        if self.calls.len() == OPEN_CALLS {
            self.calls.pop_front();
        }
        self.calls.push_back(call);
    }

    pub fn take_call(&mut self, id: &str) -> Option<OpenCall> {
        let i = self.calls.iter().position(|c| c.id == id)?;
        self.calls.remove(i)
    }

    pub fn open_calls(&self) -> usize {
        self.calls.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn convo_caps_cut_on_lines_and_characters() {
        assert_eq!(cap_text("a\nb\nc", 100, Some(2)), ("a\nb".into(), true, 5));
        assert_eq!(cap_text("a\nb\n", 100, Some(2)), ("a\nb".into(), false, 0));
        assert_eq!(cap_text("héllo", 2, None), ("h".into(), true, 6));
        assert_eq!(cap_text("ok", 2, None), ("ok".into(), false, 0));
        assert_eq!(line_of(seq_of(4096, 3)), 4096);
        assert!(seq_of(10, 255) < seq_of(11, 0));
        assert!(seq_of(10, MAX_BLOCKS - 1) < seq_of(11, 0));
    }

    #[test]
    fn convo_seqs_of_300_blocks_are_distinct() {
        let seqs: Vec<u64> = (0..300).map(|b| seq_of(77, b)).collect();
        assert!(seqs.windows(2).all(|w| w[0] < w[1]));
        assert!(seqs.iter().all(|s| line_of(*s) == 77));
    }

    #[test]
    #[should_panic(expected = "does not fit")]
    fn convo_a_block_past_the_limit_is_refused() {
        seq_of(0, MAX_BLOCKS);
    }

    #[test]
    fn convo_open_calls_are_bounded() {
        let mut f = ConvoFold::from_start();
        for i in 0..OPEN_CALLS + 5 {
            f.open_call(OpenCall {
                id: i.to_string(),
                seq: i as u64,
                tool: "Bash".into(),
            });
        }
        assert_eq!(f.open_calls(), OPEN_CALLS);
        assert!(f.take_call("0").is_none(), "the oldest was forgotten");
        assert_eq!(f.take_call("68").map(|c| c.seq), Some(68));
    }
}
