//! Reading a record again for what the ring does not hold: a page of
//! messages before one, and one message in full.  Read, folded and
//! dropped; nothing here stays in memory.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use marspot_agent::types::convo::{CallStatus, ConvoCaps, ConvoFold, ConvoMsg, ConvoSink, OpenCall, line_of};

use super::FoldFn;

/// The first window read back from a page's end, doubled while the page
/// is not full, up to `MAX_BACK`.
const FIRST_BACK: u64 = 256 * 1024;
const MAX_BACK: u64 = 8 * 1024 * 1024;
/// The longest record line read to expand a message in.
const MAX_LINE: u64 = 16 * 1024 * 1024;

#[derive(Default)]
struct Collect(Vec<ConvoMsg>);

impl ConvoSink for Collect {
    fn message(&mut self, m: ConvoMsg) {
        self.0.push(m);
    }
    fn status(&mut self, seq: u64, s: CallStatus) {
        if let Some(m) = self.0.iter_mut().rev().find(|m| m.seq == seq) {
            m.status = Some(s);
        }
    }
}

fn read_range(path: &Path, from: u64, to: u64) -> std::io::Result<Vec<u8>> {
    let mut f = File::open(path)?;
    f.seek(SeekFrom::Start(from))?;
    let mut buf = Vec::with_capacity((to - from) as usize);
    f.take(to - from).read_to_end(&mut buf)?;
    Ok(buf)
}

/// Up to `limit` messages before message `before`, oldest first, and
/// whether there are older ones.  A call whose result comes after the
/// page's end shows the status it had at the end of the page.
pub(crate) fn before(path: &Path, fold: FoldFn, before: u64, limit: usize) -> std::io::Result<(Vec<ConvoMsg>, bool)> {
    let end = line_of(before);
    let mut back = FIRST_BACK;
    loop {
        let start = end.saturating_sub(back);
        let buf = read_range(path, start, end)?;
        let mut st = ConvoFold::from(start);
        let mut got = Collect::default();
        fold(&buf, &mut st, &ConvoCaps::DEFAULT, &mut got);
        got.0.retain(|m| m.seq < before);
        if got.0.len() >= limit || start == 0 || back >= MAX_BACK {
            let skip = got.0.len().saturating_sub(limit);
            let older = skip > 0 || start > 0;
            return Ok((got.0.split_off(skip), older));
        }
        back *= 2;
    }
}

/// Message `seq` with the caps for one message asked for in full.  A
/// tool result needs its call (`call`: id, call's seq, tool) to say
/// what its text is.
pub(crate) fn expand(path: &Path, fold: FoldFn, seq: u64, call: Option<(String, u64, String)>) -> std::io::Result<Option<ConvoMsg>> {
    let at = line_of(seq);
    let len = std::fs::metadata(path)?.len();
    if at >= len {
        return Ok(None);
    }
    let mut buf = read_range(path, at, len.min(at + MAX_LINE))?;
    let Some(nl) = buf.iter().position(|b| *b == b'\n') else { return Ok(None) };
    buf.truncate(nl + 1);
    let mut st = ConvoFold::from_boundary(at);
    if let Some((id, seq, tool)) = call {
        st.open_call(OpenCall { id, seq, tool });
    }
    let mut got = Collect::default();
    fold(&buf, &mut st, &ConvoCaps::EXPANDED, &mut got);
    Ok(got.0.into_iter().find(|m| m.seq == seq))
}
