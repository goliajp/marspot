//! The look for a start's files, one thread per pane and agent at a
//! time.  A look on a dead network volume can hang for good; a later
//! start of the same pane's agent waits on the look already running
//! (or queues behind it, when it reads another pane's record or another
//! directory) instead of starting one more thread that hangs too.
//!
//! Every waiting start is offered, as the look goes, its line with the
//! flags that need no look and the files found so far, which its run
//! types if the look is not done by the start's deadline.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use super::carry::{fit, gone, names_file, on_typed};
use super::io::spawn;
use super::{Agent, ROWS_CAP, of};
use crate::plugins::pty_op::Job;

/// Starts waiting on one look at most; the oldest goes on with what it
/// has.
const WAITERS_CAP: usize = 8;
/// Looks queued behind the running one, per pane and agent.
const QUEUED_CAP: usize = 4;

struct Waiter {
    job: Arc<Job>,
    /// The line with the placeholder.
    line: String,
}

struct Look {
    from: u64,
    cwd: Option<String>,
    waiters: Vec<Waiter>,
}

/// The look running for one pane and agent.
struct Running {
    now: Look,
    /// The record being looked at, once read.
    record: Option<Vec<String>>,
    /// Per pair of `record`: whether its file is gone, once looked for.
    found: Vec<Option<bool>>,
    queued: Vec<Look>,
}

type Key = (u64, &'static str);

static LOOKS: Mutex<Option<HashMap<Key, Running>>> = Mutex::new(None);

fn looks() -> MutexGuard<'static, Option<HashMap<Key, Running>>> {
    LOOKS.lock().unwrap_or_else(|p| p.into_inner())
}

/// The waiter's run goes on with what it has been offered.
fn release(w: Waiter) {
    w.job.finish(Ok(None));
}

fn push(waiters: &mut Vec<Waiter>, w: Waiter) {
    if waiters.len() >= WAITERS_CAP {
        release(waiters.remove(0));
    }
    waiters.push(w);
}

/// The flags of the record a look has come to: those needing no look
/// and those whose file was found; a file not looked for yet is out.
fn so_far(r: &Running) -> Option<Vec<String>> {
    let record = r.record.as_ref()?;
    let pairs = record.chunks(2).enumerate();
    let kept = pairs.filter(|(i, p)| match r.found.get(*i).copied().flatten() {
        Some(gone) => !gone,
        None => !names_file(&p[0], p.get(1).map_or("", String::as_str)),
    });
    Some(kept.flat_map(|(_, p)| p.iter().cloned()).collect())
}

/// Offer waiter `w` its line with what the look has come to, typed as
/// marspot's own start if its run goes on without the rest.
fn offer_to(sid: u64, agent: Agent, r: &Running, w: &Waiter) {
    if let (Some(words), Some(record)) = (so_far(r), r.record.as_deref()) {
        let (line, typed) = fit(sid, &w.line, &words);
        w.job.offer(line, on_typed(r.now.from, sid, agent, Some(record), typed));
    }
}

fn offer(sid: u64, agent: Agent, r: &Running) {
    for w in &r.now.waiters {
        offer_to(sid, agent, r, w);
    }
}

/// Look for the files of pane `from`'s record for the start of pane
/// `sid`'s `agent` in `cwd`, and finish `job` with `line` written.
pub(super) fn look(from: u64, sid: u64, agent: Agent, cwd: Option<String>, job: Arc<Job>, line: String) {
    let key = (sid, agent.key());
    let w = Waiter { job, line };
    let mut all = looks();
    let map = all.get_or_insert_with(HashMap::new);
    if let Some(r) = map.get_mut(&key) {
        if r.now.from == from && r.now.cwd == cwd {
            offer_to(sid, agent, r, &w);
            push(&mut r.now.waiters, w);
        } else if let Some(q) = r.queued.iter_mut().find(|q| q.from == from && q.cwd == cwd) {
            push(&mut q.waiters, w);
        } else {
            if r.queued.len() >= QUEUED_CAP {
                r.queued.remove(0).waiters.into_iter().for_each(release);
            }
            r.queued.push(Look { from, cwd, waiters: vec![w] });
        }
        return;
    }
    if map.len() >= ROWS_CAP {
        marspot::lx_warn!("launch_flags.looks_full", &format!("pane {sid}: {} looks for files hang already; started without its file flags", map.len()));
        release(w);
        return;
    }
    map.insert(key, Running { now: Look { from, cwd, waiters: vec![w] }, record: None, found: Vec::new(), queued: Vec::new() });
    drop(all);
    if !spawn(move || run(sid, agent)) {
        let gone = looks().as_mut().and_then(|m| m.remove(&key));
        for l in gone.into_iter().flat_map(|r| std::iter::once(r.now).chain(r.queued)) {
            l.waiters.into_iter().for_each(release);
        }
    }
}

/// On the look's own thread: every look for pane `sid`'s `agent`, the
/// running one and then those queued.  May block.
fn run(sid: u64, agent: Agent) {
    let key = (sid, agent.key());
    let with = |f: &mut dyn FnMut(&mut Running)| {
        if let Some(r) = looks().as_mut().and_then(|m| m.get_mut(&key)) {
            f(r);
        }
    };
    loop {
        let mut at = None;
        with(&mut |r| at = Some((r.now.from, r.now.cwd.clone())));
        let Some((from, cwd)) = at else { return };
        let record = of(from, agent);
        with(&mut |r| {
            r.record = Some(record.clone());
            r.found = vec![None; record.len().div_ceil(2)];
            offer(sid, agent, r);
        });
        let mut words = Vec::new();
        for (i, pair) in record.chunks(2).enumerate() {
            let [flag, value] = pair else { continue };
            #[cfg(test)]
            drop(tests::HOLD.lock().unwrap_or_else(|p| p.into_inner()));
            let g = gone(sid, flag, value, cwd.as_deref());
            if !g {
                words.extend([flag.clone(), value.clone()]);
            }
            with(&mut |r| {
                r.found[i] = Some(g);
                offer(sid, agent, r);
            });
        }
        let Some((typed, more)) = finish(key, &words) else { return };
        // a start whose run went on before the look finished has been
        // taken as marspot's own already, with the line it typed
        if let Some(typed) = typed {
            on_typed(from, sid, agent, Some(&record), typed)();
        }
        if !more {
            return;
        }
    }
}

/// Finish the waiters of the look done for `key` with `words`, and go
/// on to the next look queued: the flags the last line that counted
/// holds, and whether a look is next.
fn finish(key: Key, words: &[String]) -> Option<(Option<Vec<String>>, bool)> {
    let mut all = looks();
    let map = all.as_mut()?;
    let r = map.get_mut(&key)?;
    let mut typed = None;
    for w in r.now.waiters.drain(..) {
        let (line, holds) = fit(key.0, &w.line, words);
        if w.job.finish(Ok(Some(line))) {
            typed = Some(holds);
        }
    }
    if r.queued.is_empty() {
        map.remove(&key);
        return Some((typed, false));
    }
    r.now = r.queued.remove(0);
    r.record = None;
    r.found.clear();
    Some((typed, true))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// Held by a test, every look stops before it looks for a file, as
    /// one on a dead network volume does.
    pub(crate) static HOLD: Mutex<()> = Mutex::new(());

    /// The looks running, and how many starts wait on each.
    pub(crate) fn running() -> Vec<(u64, usize)> {
        looks().as_ref().map(|m| m.iter().map(|((sid, _), r)| (*sid, r.now.waiters.len())).collect()).unwrap_or_default()
    }
}
