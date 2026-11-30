//! Claude's own session records, read with the parser the app uses:
//! the points each session spent per hour, and when a record says the
//! account refused.  Files are streamed a block at a time; a file not
//! written since `from` is skipped.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Instant, UNIX_EPOCH};

use marspot_agent::types::{Compacted, FoldSink, ModelId, RecordFold, Reply, TaskChange, Tokens};

use crate::words::HOUR;

const BLOCK: usize = 8 << 20;

/// A refusal a record shows: when, the session, and the limit named.
#[derive(Clone, Debug, PartialEq)]
pub struct Refusal {
    pub at: i64,
    pub session: String,
    pub limit: String,
}

#[derive(Debug, Default)]
pub struct Records {
    /// Points per (session, hour start).
    pub points: BTreeMap<(String, i64), f64>,
    /// Each session's replies: when, model, tokens.
    pub replies: BTreeMap<String, Vec<(i64, ModelId, Tokens)>>,
    pub refusals: Vec<Refusal>,
    pub files: usize,
    pub bytes: u64,
    /// The time ran out before every file was read.
    pub cut: bool,
}

/// Every record file under `roots` written at or after `from`, with its
/// session: `<project>/<session>.jsonl` and
/// `<project>/<session>/subagents/<agent>.jsonl`.
pub fn files(roots: &[PathBuf], from: i64) -> Vec<(PathBuf, String)> {
    let recent = |p: &Path| p.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.duration_since(UNIX_EPOCH).is_ok_and(|d| d.as_secs() as i64 >= from));
    let list = |d: &Path| -> Vec<PathBuf> { std::fs::read_dir(d).into_iter().flatten().filter_map(|e| e.ok()).map(|e| e.path()).collect() };
    let mut out = Vec::new();
    for project in roots.iter().flat_map(|r| list(r)) {
        for p in list(&project) {
            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
            if p.extension().is_some_and(|e| e == "jsonl") && recent(&p) {
                out.push((p, stem));
            } else if p.is_dir() {
                out.extend(list(&p.join("subagents")).into_iter().filter(|a| a.extension().is_some_and(|e| e == "jsonl") && recent(a)).map(|a| (a, stem.clone())));
            }
        }
    }
    marspot_sort::all(&mut out);
    out
}

struct Sink<'a> {
    session: &'a str,
    from: i64,
    out: &'a mut Records,
}

impl FoldSink for Sink<'_> {
    fn used(&mut self, r: &Reply) {
        let (Some(model), at) = (r.model, r.at as i64) else { return };
        if at < self.from {
            return;
        }
        let pts = marspot_agent::prices::weeks(model.as_str(), &r.grew) * 100.0;
        *self.out.points.entry((self.session.to_string(), at - at.rem_euclid(HOUR))).or_default() += pts;
        self.out.replies.entry(self.session.to_string()).or_default().push((at, model, r.grew));
    }
    fn compacted(&mut self, _: Compacted) {}
    fn task(&mut self, _: TaskChange<'_>) {}
}

/// A record line's refusal: its own top-level `quotaLimits` with status
/// `rejected`, or a top-level `apiErrorType` of a rate limit.  Text that
/// only quotes such a record is not one.
fn refusal(line: &str, session: &str) -> Option<Refusal> {
    let v = marspot_json::parse(line).ok()?;
    let at = marspot_adapters::claude::text::record_time(&v)? as i64;
    let limit = match (v.get("quotaLimits"), v.str_at("apiErrorType")) {
        (Some(q), _) if q.str_at("status") == Some("rejected") => q.str_at("rateLimitType").unwrap_or("-").to_string(),
        (_, Some("rate_limit_error")) => "rate_limit_error".to_string(),
        _ => return None,
    };
    Some(Refusal { at, session: session.to_string(), limit })
}

fn has(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// One file, streamed: the bytes from the fold's offset on go to the
/// parser, and each whole line that names a limit is looked at.
fn one(path: &Path, session: &str, from: i64, deadline: Instant, out: &mut Records) -> std::io::Result<bool> {
    let mut f = File::open(path)?;
    let mut st = RecordFold::from_start();
    let mut buf: Vec<u8> = Vec::new();
    let mut block = vec![0u8; BLOCK];
    loop {
        let n = f.read(&mut block)?;
        if n == 0 {
            return Ok(true);
        }
        out.bytes += n as u64;
        buf.extend_from_slice(&block[..n]);
        let start = st.at;
        marspot_adapters::claude::fold(&buf, &mut st, &mut Sink { session, from, out });
        let done = (st.at - start) as usize;
        for line in buf[..done].split(|b| *b == b'\n') {
            if (has(line, b"\"quotaLimits\"") || has(line, b"\"apiErrorType\""))
                && let Some(r) = std::str::from_utf8(line).ok().and_then(|l| refusal(l, session))
                && r.at >= from
            {
                out.refusals.push(r);
            }
        }
        buf.drain(..done);
        if Instant::now() > deadline {
            return Ok(false);
        }
    }
}

/// Read `files` on `threads` threads until `deadline`.
pub fn read(files: &[(PathBuf, String)], from: i64, threads: usize, deadline: Instant) -> Records {
    let next = AtomicUsize::new(0);
    let all = Mutex::new(Records::default());
    std::thread::scope(|s| {
        for _ in 0..threads.max(1) {
            s.spawn(|| {
                let mut mine = Records::default();
                while let Some((p, session)) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let whole = one(p, session, from, deadline, &mut mine).unwrap_or(true);
                    mine.files += 1;
                    if !whole || Instant::now() > deadline {
                        mine.cut = true;
                        break;
                    }
                }
                let mut a = all.lock().unwrap_or_else(|p| p.into_inner());
                for (k, v) in mine.points {
                    *a.points.entry(k).or_default() += v;
                }
                for (k, mut v) in mine.replies {
                    a.replies.entry(k).or_default().append(&mut v);
                }
                a.refusals.extend(mine.refusals);
                a.files += mine.files;
                a.bytes += mine.bytes;
                a.cut |= mine.cut;
            });
        }
    });
    let mut r = all.into_inner().unwrap_or_else(|p| p.into_inner());
    for v in r.replies.values_mut() {
        marspot_sort::by_key(v, |x| x.0);
    }
    // one refusal a session a minute: a refused turn is retried
    marspot_sort::by(&mut r.refusals, |a, b| (&a.session, a.at).cmp(&(&b.session, b.at)));
    r.refusals.dedup_by(|b, a| a.session == b.session && b.at - a.at < 60);
    marspot_sort::by_key(&mut r.refusals, |x| x.at);
    r
}
