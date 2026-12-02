//! The audit log's own thread and file: `<state dir>/control-audit.log`,
//! mode 0600, append only, rotated at 8 MiB keeping 8 files.
//!
//! The thread sleeps on its queue, and only while a merged line is held
//! does it also wake at the moment that line is due.  The queue is
//! bounded; what does not fit is counted and the count written with the
//! next line.  Before the shell execs or exits, everything sent and
//! everything held is written out (`hook_exits`).

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::audit::{Merger, Rec};
use queue::{Event, Next, Queue};

#[path = "audit_queue.rs"]
mod queue;

pub(super) const ROTATE_BYTES: u64 = 8 * 1024 * 1024;
pub(super) const KEEP_FILES: usize = 8;
/// How long an exec or exit of the shell waits for the log at most: the
/// main thread waits, with the windows already put away.
pub(crate) const EXIT_WITHIN: Duration = Duration::from_secs(5);

/// Where the writer puts finished lines: the file, or a test's own.
pub(super) type Sink = Box<dyn FnMut(&[String]) + Send>;

/// Closes the queue when the last [`Audit`] goes, so the writer writes
/// what it holds and ends.
struct Closer(Arc<Queue>);

impl Drop for Closer {
    fn drop(&mut self) {
        self.0.close();
    }
}

#[derive(Clone)]
pub(crate) struct Audit {
    q: Arc<Closer>,
    dropped: Arc<AtomicU64>,
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

pub(super) fn log_path() -> PathBuf {
    marspot_term::paths::state_root().join("control-audit.log")
}

impl Audit {
    pub fn start() -> Audit {
        hook_exits();
        Audit::at(log_path(), ROTATE_BYTES)
    }

    pub fn at(path: PathBuf, rotate_at: u64) -> Audit {
        Audit::with_sink(Box::new(move |lines| write_file(&path, rotate_at, lines)))
    }

    pub(super) fn with_sink(mut sink: Sink) -> Audit {
        let q = Arc::new(Queue::default());
        let dropped = Arc::new(AtomicU64::new(0));
        let (wq, d) = (Arc::clone(&q), Arc::clone(&dropped));
        let spawned = marspot_term::threads::Builder::new().name("control-audit".into()).spawn(move || {
            let _gone = Gone(Arc::clone(&wq));
            run(&wq, &mut sink, &d);
        });
        if let Err(e) = spawned {
            q.writer_gone();
            marspot::lx_warn!("shell.control.audit_thread_failed", &format!("{e}"));
        }
        Audit { q: Arc::new(Closer(q)), dropped }
    }

    fn send(&self, e: Event) {
        if !self.q.0.push(e) {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn record(&self, rec: Rec) {
        self.send(Event::Rec(rec));
    }

    pub fn refused(&self, caller: String, code: &'static str, op: &'static str, pane: String) {
        self.send(Event::Refused { caller, code, op, pane, at_ms: now_ms() });
    }

    /// A finished line, never merged with another.
    pub fn line(&self, line: String) {
        self.send(Event::Line(line));
    }

    /// Wait, however long it takes, until everything sent so far is in
    /// the file, merged lines included.  Not for the main thread.
    pub fn flush(&self) {
        let _ = self.flush_until(None);
    }

    /// [`flush`](Self::flush), giving up at `deadline`; then the entries
    /// sent and not yet in the file.
    pub fn flush_until(&self, deadline: Option<Instant>) -> Result<(), usize> {
        let (tx, rx) = marspot_chan::sync_channel(1);
        let answered = self.q.0.push(Event::Flush(tx))
            && match deadline {
                None => rx.recv().is_ok(),
                Some(at) => rx.recv_timeout(at.saturating_duration_since(Instant::now())).is_ok(),
            };
        if answered { Ok(()) } else { Err(self.q.0.outstanding()) }
    }

    /// Everything out before the process execs or exits, within
    /// [`EXIT_WITHIN`]; said in the log when not.
    pub fn before_exit(&self, why: &str) -> bool {
        let out = self.flush_until(Some(Instant::now() + EXIT_WITHIN));
        if let Err(n) = out {
            let msg = format!("{why}: {n} entries not in the file after {} ms", EXIT_WITHIN.as_millis());
            marspot::lx_warn!("shell.control.audit_flush_gave_up", &msg);
        }
        out.is_ok()
    }
}

/// Have every exec of this image and every exit of this process write
/// the hub's audit log out first.
pub(super) fn hook_exits() {
    use crate::platform::exec_hooks::{self, ExecHook};
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        exec_hooks::register(ExecHook { name: "audit", before: || hub_before_exit("exec"), failed: None, carry: None });
        // SAFETY: registers a plain function taking nothing
        if unsafe { libc::atexit(at_exit) } != 0 {
            marspot::lx_warn!("shell.control.audit_atexit_failed", "an exit may lose held audit lines");
        }
    });
}

extern "C" fn at_exit() {
    hub_before_exit("exit");
}

fn hub_before_exit(why: &str) {
    if let Some(h) = super::hub() {
        h.audit.before_exit(why);
    }
}

/// Tells the queue the writer ended, however it ended.
struct Gone(Arc<Queue>);

impl Drop for Gone {
    fn drop(&mut self) {
        self.0.writer_gone();
    }
}

fn run(q: &Queue, sink: &mut Sink, dropped: &AtomicU64) {
    let mut m = Merger::default();
    let utc = |ms: u64| utc_text(ms);
    loop {
        let until = m.due().map(|due| Instant::now() + Duration::from_millis(due.saturating_sub(now_ms())));
        let lines = match q.next(until) {
            Next::Due => m.flush_due(now_ms(), &utc),
            Next::Event(Event::Rec(r)) => m.add(r, &utc),
            Next::Event(Event::Refused { caller, code, op, pane, at_ms }) => m.refused(&caller, code, op, &pane, at_ms, &utc),
            Next::Event(Event::Line(l)) => {
                let mut lines = m.flush_due(now_ms(), &utc);
                lines.push(l);
                lines
            }
            Next::Event(Event::Flush(ack)) => {
                write(sink, &m.flush_all(&utc), dropped);
                q.holding(0);
                let _ = ack.send(());
                continue;
            }
            Next::Closed => {
                write(sink, &m.flush_all(&utc), dropped);
                q.holding(0);
                return;
            }
        };
        write(sink, &lines, dropped);
        q.holding(m.held());
    }
}

/// `lines` to the sink, after the count of entries that did not fit.
fn write(sink: &mut Sink, lines: &[String], dropped: &AtomicU64) {
    if lines.is_empty() {
        return;
    }
    match dropped.swap(0, Ordering::Relaxed) {
        0 => sink(lines),
        lost => {
            let mut all = vec![format!("{{\"at\":\"{}\",\"dropped_lines\":{lost}}}", utc_text(now_ms()))];
            all.extend_from_slice(lines);
            sink(&all);
        }
    }
}

fn write_file(path: &Path, rotate_at: u64, lines: &[String]) {
    let mut body = String::new();
    for l in lines {
        body.push_str(l);
        body.push('\n');
    }
    if std::fs::metadata(path).is_ok_and(|m| m.len() + body.len() as u64 > rotate_at) {
        rotate(path);
    }
    let file = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(path);
    let written = file.and_then(|mut f| f.write_all(body.as_bytes()));
    if let Err(e) = written {
        marspot::lx_warn!("shell.control.audit_write_failed", &format!("{e}"));
    }
}

/// `log` → `log.1` → … → `log.7`; the oldest goes.
pub(crate) fn rotate(path: &Path) {
    let numbered = |n: usize| PathBuf::from(format!("{}.{n}", path.display()));
    let _ = std::fs::remove_file(numbered(KEEP_FILES - 1));
    for n in (1..KEEP_FILES - 1).rev() {
        let _ = std::fs::rename(numbered(n), numbered(n + 1));
    }
    let _ = std::fs::rename(path, numbered(1));
}

/// `ms` after the epoch as `YYYY-MM-DDTHH:MM:SS.mmmZ`.
pub(super) fn utc_text(ms: u64) -> String {
    let secs = ms / 1000;
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // civil date from days since 1970-01-01 (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z", rem / 3600, rem / 60 % 60, rem % 60, ms % 1000)
}

/// The last `n` lines of the log, reaching into the file before it
/// when the log has fewer.
pub(super) fn tail(path: &Path, n: usize) -> Vec<String> {
    let mut out = last_lines(path, n);
    if out.len() < n {
        let mut older = last_lines(&PathBuf::from(format!("{}.1", path.display())), n - out.len());
        older.append(&mut out);
        out = older;
    }
    out
}

/// The last `n` lines of one file, read backwards from its end a block
/// at a time until they are all in.
pub(super) fn last_lines(path: &Path, n: usize) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};
    const BLOCK: u64 = 16 * 1024;
    let Ok(mut f) = std::fs::File::open(path) else { return Vec::new() };
    let Ok(len) = f.seek(SeekFrom::End(0)) else { return Vec::new() };
    let (mut buf, mut at, mut newlines) = (Vec::new(), len, 0usize);
    // n whole lines need n + 1 newlines unless the file's start is in
    while at > 0 && newlines <= n {
        let step = BLOCK.min(at);
        at -= step;
        let mut block = vec![0; step as usize];
        if f.seek(SeekFrom::Start(at)).is_err() || f.read_exact(&mut block).is_err() {
            return Vec::new();
        }
        newlines += block.iter().filter(|b| **b == b'\n').count();
        block.append(&mut buf);
        buf = block;
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<&str> = text.lines().collect();
    if at > 0 && !lines.is_empty() {
        // cut mid-line
        lines.remove(0);
    }
    lines[lines.len().saturating_sub(n)..].iter().map(|l| l.to_string()).collect()
}
