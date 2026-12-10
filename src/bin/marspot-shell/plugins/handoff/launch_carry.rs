//! The flags a start of a pane's agent carries, ready to put on its
//! line.  A flag naming a file that is not there is left out of that
//! start with a warning and stays on record.
//!
//! Looking for a file can block (a network volume), so on the main
//! thread the line goes into the run with a placeholder where the flags
//! go, and the run's first step waits for a thread that looks for the
//! files and writes the line (`launch_check.rs`).  Past [`LOOK_WAIT`]
//! the run goes on with the flags that need no look and the files found
//! so far, taken as marspot's own start; a line too long to type is
//! never started.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::check;
use super::io::{loaded, off_main, on_main, persist};
use super::{Agent, apply, minus, now, of, of_now, started};
use crate::plugins::handoff::launch_line;
use crate::plugins::pty_op::{Job, MAX_PAYLOAD, OnTyped, PtyCommand, PtyOp, Step, StepKind};

/// How long a start waits, on its run's clock, for its files to be
/// looked for.
const LOOK_WAIT: Duration = Duration::from_secs(25);

/// Where the flags go on a line not written yet; a plain word, so it
/// is typed as it is.
pub(crate) const MARK: &str = "@marspot-carried-flags@";

/// The flags one start of pane `sid`'s `agent` carries.
pub(crate) struct Carry {
    /// The pane whose record the flags are read from.
    from: u64,
    sid: u64,
    agent: Agent,
    cwd: Option<String>,
    /// None: not known yet, the placeholder stands in.
    words: Option<Vec<String>>,
}

/// The flags to start pane `sid`'s `agent` with, run in `cwd`.
pub(crate) fn for_start(sid: Option<u64>, agent: Agent, cwd: Option<&str>) -> Carry {
    match sid {
        Some(sid) => for_pane(sid, sid, agent, cwd),
        None => Carry { from: 0, sid: 0, agent, cwd: None, words: Some(Vec::new()) },
    }
}

/// As [`for_start`], for pane `sid` with the flags pane `from` keeps:
/// a pane opened again for a kept one.
pub(crate) fn for_pane(from: u64, sid: u64, agent: Agent, cwd: Option<&str>) -> Carry {
    let cwd = cwd.map(String::from);
    let words = if on_main() { known(from, sid, agent) } else { Some(resolve(from, sid, agent, cwd.as_deref())) };
    Carry { from, sid, agent, cwd, words }
}

/// Without waiting on a disk: the pane's flags when the table is in
/// memory and none of them names a file to look for.
fn known(from: u64, sid: u64, agent: Agent) -> Option<Vec<String>> {
    let words = of_now(from, agent)?;
    if words.chunks(2).any(|p| names_file(&p[0], p.get(1).map_or("", String::as_str))) {
        return None;
    }
    if now(|t| started(t, from, sid, agent, words.clone(), Some(Vec::new()))) == Some(true) {
        off_main(move || persist(sid));
    }
    Some(words)
}

/// May block.
fn resolve(from: u64, sid: u64, agent: Agent, cwd: Option<&str>) -> Vec<String> {
    let (words, left) = split(sid, &of(from, agent), cwd);
    if loaded(|t| started(t, from, sid, agent, words.clone(), Some(left))) {
        persist(sid);
    }
    words
}

pub(super) fn names_file(flag: &str, value: &str) -> bool {
    matches!(flag, "--append-system-prompt-file" | "--system-prompt-file") || (flag == "--mcp-config" && !value.trim_start().starts_with('{'))
}

/// Whether the file `flag value` names is gone; false for a flag that
/// names none, or a relative path with no directory to look in.  May
/// block.
pub(super) fn gone(sid: u64, flag: &str, value: &str, cwd: Option<&str>) -> bool {
    let path = match (Path::new(value).is_absolute(), cwd) {
        (true, _) => Some(PathBuf::from(value)),
        (false, Some(d)) => Some(Path::new(d).join(value)),
        (false, None) => None,
    };
    let gone = names_file(flag, value) && path.is_some_and(|p| !p.exists());
    if gone {
        marspot::lx_warn!("launch_flags.file_missing", &format!("pane {sid}: {flag} {value} is not there; started without it"));
    }
    gone
}

/// `words` split into the pairs to start with and those whose file is
/// gone.  May block.
pub(crate) fn split(sid: u64, words: &[String], cwd: Option<&str>) -> (Vec<String>, Vec<String>) {
    let (mut kept, mut left) = (Vec::new(), Vec::new());
    for pair in words.chunks(2) {
        let [flag, value] = pair else { continue };
        let to = if gone(sid, flag, value, cwd) { &mut left } else { &mut kept };
        to.extend([flag.clone(), value.clone()]);
    }
    (kept, left)
}

#[cfg(test)]
/// `words` without the file flags whose file is not there.  May block.
pub(crate) fn present(sid: u64, words: &[String], cwd: Option<&str>) -> Vec<String> {
    split(sid, words, cwd).0
}

/// `cmd` with `words` after it, each one word.
pub(crate) fn append(cmd: PtyCommand, words: &[String]) -> PtyCommand {
    words.iter().fold(cmd, |c, w| launch_line::word(c, w))
}

/// `words` as [`append`] writes them on a line, each after a space.
fn rendered(words: &[String]) -> String {
    let line = append(PtyCommand::new("x"), words).to_bytes().unwrap_or_default();
    let line = String::from_utf8_lossy(&line);
    line.strip_prefix('x').and_then(|l| l.strip_suffix('\r')).unwrap_or_default().to_string()
}

fn mark() -> String {
    format!(" {MARK}")
}

/// `line` with `words` where its placeholder is.
pub(super) fn with(line: &str, words: &[String]) -> String {
    line.replacen(&mark(), &rendered(words), 1)
}

/// As [`with`], or without any flags when that is too long to type;
/// with the flags it holds.
pub(super) fn fit(sid: u64, line: &str, words: &[String]) -> (String, Vec<String>) {
    let full = with(line, words);
    if full.len() <= MAX_PAYLOAD {
        return (full, words.to_vec());
    }
    marspot::lx_warn!("launch_flags.too_long", &format!("pane {sid}: the line with its flags is {} B, over {MAX_PAYLOAD} B; started with its mode only", full.len()));
    // without its mode the agent would take its settings' default
    let perm = super::mode::split(words).1;
    (with(line, &perm), perm)
}

/// What to do once a line with `typed` of pane `from`'s `record` is
/// typed for pane `sid`'s `agent`: take it as marspot's own start, the
/// rest of `record` left out, so its argv does not change the row.  No
/// `record`: it was not in memory, and what the row leaves out stands.
pub(super) fn on_typed(from: u64, sid: u64, agent: Agent, record: Option<&[String]>, typed: Vec<String>) -> OnTyped {
    let left = record.map(|r| minus(r, &typed));
    Box::new(move || apply(move |t| started(t, from, sid, agent, typed, left).then_some(sid)))
}

/// The pairs of `words` that name no file to look for.
pub(super) fn no_look(words: &[String]) -> Vec<String> {
    words.chunks(2).filter(|p| !names_file(&p[0], p.get(1).map_or("", String::as_str))).flatten().cloned().collect()
}

impl Carry {
    /// The words to put where the flags go: the flags, or the
    /// placeholder [`Carry::op`] replaces.
    pub(crate) fn words(&self) -> Vec<String> {
        self.words.clone().unwrap_or_else(|| vec![MARK.to_string()])
    }

    pub(crate) fn append(&self, cmd: PtyCommand) -> PtyCommand {
        append(cmd, &self.words())
    }

    /// `op`, whose line holds the placeholder when the flags are not
    /// known yet, made to wait first for the line with them in.  None
    /// when a line it types is too long, or a placeholder is wanted and
    /// none of its lines holds one: decided before anything runs, so a
    /// running agent is never stopped for a start that cannot be typed.
    pub(crate) fn op(self, mut op: PtyOp) -> Option<PtyOp> {
        let longest = op.steps.iter().filter_map(|s| match &s.kind {
            StepKind::Send(b) => Some(b.len()),
            _ => None,
        });
        if let Some(n) = longest.max().filter(|n| *n > MAX_PAYLOAD) {
            marspot::lx_warn!("launch_flags.too_long", &format!("pane {}: a line of {n} B, over {MAX_PAYLOAD} B; {} not started", self.sid, op.name));
            return None;
        }
        if self.words.is_some() {
            return Some(op);
        }
        let mark = mark();
        let (i, line) = op.steps.iter().enumerate().find_map(|(i, s)| match &s.kind {
            StepKind::Send(b) => String::from_utf8(b.clone()).ok().filter(|l| l.contains(&mark)).map(|l| (i, l)),
            _ => None,
        })?;
        // the record in memory bounds every line the look can write
        let record = of_now(self.from, self.agent);
        if let Some(n) = record.as_deref().map(|r| with(&line, r).len()).filter(|n| *n > MAX_PAYLOAD) {
            marspot::lx_warn!("launch_flags.too_long", &format!("pane {}: the line with its flags is {n} B, over {MAX_PAYLOAD} B; {} not started", self.sid, op.name));
            return None;
        }
        let (unready, typed) = fit(self.sid, &line, &no_look(record.as_deref().unwrap_or_default()));
        let job = Job::new();
        job.offer(unready.clone(), on_typed(self.from, self.sid, self.agent, record.as_deref(), typed));
        op.steps[i].kind = StepKind::SendJob { job: Arc::clone(&job), unready: unready.into_bytes() };
        op.steps.insert(0, Step::await_work(Arc::clone(&job), LOOK_WAIT).named("carried_flags"));
        let Carry { from, sid, agent, cwd, .. } = self;
        check::look(from, sid, agent, cwd, job, line);
        Some(op)
    }
}

#[cfg(test)]
impl Carry {
    /// A start whose flags are looked up the way the main thread does.
    pub(crate) fn later(sid: u64, agent: Agent, cwd: Option<&str>) -> Carry {
        Carry { from: sid, sid, agent, cwd: cwd.map(String::from), words: None }
    }
}
