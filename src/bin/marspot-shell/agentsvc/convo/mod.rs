//! The `convo` service: each agent pane's conversation as messages, for
//! clients that cannot see the screen.
//!
//! An adapter says which record a pane's session writes and how to fold
//! it (`Bound`); this service names no agent.  Per pane it keeps the
//! newest messages (`held`), reads older ones back from the record on
//! request (`page`), and while someone subscribes, watches the record
//! file and rings the subscribers when messages come or change.  No
//! timer: a pane nobody reads costs nothing, and a subscribed one
//! wakes only when its record is written.

mod held;
mod page;
#[cfg(test)]
mod tests;

use marspot_term::id_hash::IdMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use marspot_agent::types::convo::{ConvoCaps, ConvoFold, ConvoMsg, ConvoSink};

use held::Convo;

pub(crate) type FoldFn = fn(&[u8], &mut ConvoFold, &ConvoCaps, &mut dyn ConvoSink);

/// What an adapter knows of a pane's session.
pub(crate) struct Bound {
    pub session: String,
    pub path: PathBuf,
    pub fold: FoldFn,
}

/// An adapter's answer to "what does pane `sid` hold".
pub(crate) type Locate = fn(u64) -> Option<Bound>;

/// Panes held at once; past it the one read longest ago with no
/// subscriber is let go.
const ENTRIES: usize = 32;
/// Subscribers of one pane.
const SUBS: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Why {
    /// The pane has no session an adapter can read.
    NotBound,
    TooMany,
    Io(String),
}

pub(crate) type Bell = Arc<dyn Fn() + Send + Sync>;

struct Entry {
    convo: Convo,
    subs: Vec<(u64, Bell)>,
    watch: Option<marspot_term::fs_watch::Watcher>,
    used: Instant,
}

#[derive(Default)]
struct State {
    entries: IdMap<u64, Entry>,
    next_sub: u64,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|p| p.into_inner());
    f(g.get_or_insert_with(State::default))
}

fn locate(sid: u64) -> Option<Bound> {
    crate::host::roster::CONVO_SOURCES.iter().find_map(|l| l(sid))
}

/// The session pane `sid` holds, as its adapter names it.
pub(crate) fn session_of(sid: u64) -> Option<String> {
    locate(sid).map(|b| b.session)
}

/// What a reader gets: the messages, where the conversation stands, and
/// whether they are all of it since the reader's cursor (`snapshot`
/// false) or the newest page in place of all it held (`snapshot` true).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct View {
    pub session: String,
    pub epoch: u64,
    pub rev: u64,
    pub msgs: Vec<ConvoMsg>,
    pub older: bool,
    pub snapshot: bool,
}

/// The entry for `sid`, bound to the session its adapter names now; a
/// new session starts a new conversation (a new epoch) for the same
/// subscribers.
fn entry(st: &mut State, sid: u64) -> Result<&mut Entry, Why> {
    let b = locate(sid).ok_or(Why::NotBound)?;
    let stale = st.entries.get(&sid).is_some_and(|e| e.convo.session != b.session || e.convo.path != b.path);
    if stale && let Some(e) = st.entries.get_mut(&sid) {
        e.convo = Convo::new(b.session, b.path.clone(), b.fold);
        e.watch = None;
        if !e.subs.is_empty() {
            e.watch = watch(sid, &b.path);
        }
    } else if !st.entries.contains_key(&sid) {
        if st.entries.len() >= ENTRIES {
            let idle = st.entries.iter().filter(|(_, e)| e.subs.is_empty()).min_by_key(|(_, e)| e.used).map(|(s, _)| *s);
            st.entries.remove(&idle.ok_or(Why::TooMany)?);
        }
        let convo = Convo::new(b.session, b.path, b.fold);
        st.entries.insert(sid, Entry { convo, subs: Vec::new(), watch: None, used: Instant::now() });
    }
    let e = st.entries.get_mut(&sid).ok_or(Why::NotBound)?;
    e.used = Instant::now();
    if e.watch.is_none() {
        e.convo.catch_up();
    }
    Ok(e)
}

/// The newest `limit` messages of pane `sid`.
pub(crate) fn newest(sid: u64, limit: usize) -> Result<View, Why> {
    with(|st| {
        let c = &entry(st, sid)?.convo;
        let (msgs, older) = c.newest(limit);
        Ok(View { session: c.session.clone(), epoch: c.epoch, rev: c.rev, msgs, older, snapshot: true })
    })
}

/// What changed after `(epoch, rev)`; the newest `limit` messages when
/// the ring no longer holds every change since.
pub(crate) fn since(sid: u64, epoch: u64, rev: u64, limit: usize) -> Result<View, Why> {
    with(|st| {
        let c = &entry(st, sid)?.convo;
        if !c.has_since(epoch, rev) {
            let (msgs, older) = c.newest(limit);
            return Ok(View { session: c.session.clone(), epoch: c.epoch, rev: c.rev, msgs, older, snapshot: true });
        }
        Ok(View { session: c.session.clone(), epoch: c.epoch, rev: c.rev, msgs: c.since(rev), older: false, snapshot: false })
    })
}

/// The record pane `sid` reads, without holding the lock over file work.
fn source(sid: u64) -> Result<(String, PathBuf, FoldFn), Why> {
    with(|st| entry(st, sid).map(|e| (e.convo.session.clone(), e.convo.path.clone(), e.convo.fold_fn)))
}

/// Up to `limit` messages before `before`, and whether older ones exist.
pub(crate) fn before(sid: u64, before: u64, limit: usize) -> Result<(String, Vec<ConvoMsg>, bool), Why> {
    let (session, path, fold) = source(sid)?;
    let (msgs, older) = page::before(&path, fold, before, limit).map_err(|e| Why::Io(e.to_string()))?;
    Ok((session, msgs, older))
}

/// Message `seq` of pane `sid` in full.
pub(crate) fn expand(sid: u64, seq: u64) -> Result<(String, Option<ConvoMsg>), Why> {
    let (session, path, fold) = source(sid)?;
    // a tool result is shown by its call's tool: the ring has the call
    let call = with(|st| {
        let ring = &st.entries.get(&sid)?.convo.ring;
        let id = ring.iter().find(|h| h.m.seq == seq)?.m.call_id.clone();
        let c = ring.iter().find(|h| h.m.call_id == id && h.m.seq < seq && !id.is_empty())?;
        Some((id, c.m.seq, c.m.tool.clone()))
    });
    let m = page::expand(&path, fold, seq, call).map_err(|e| Why::Io(e.to_string()))?;
    Ok((session, m))
}

fn watch(sid: u64, path: &std::path::Path) -> Option<marspot_term::fs_watch::Watcher> {
    let w = marspot_term::fs_watch::Watcher::spawn(&[path.to_path_buf()], move || changed(sid));
    w.map_err(|e| marspot::lx_warn!("convo.watch_failed", &e.to_string(), sid = sid)).ok()
}

/// The record of `sid` was written: fold it and ring its subscribers.
fn changed(sid: u64) {
    let bells: Vec<Bell> = with(|st| {
        let Some(e) = st.entries.get_mut(&sid) else { return Vec::new() };
        if !e.convo.catch_up() {
            return Vec::new();
        }
        e.subs.iter().map(|(_, b)| Arc::clone(b)).collect()
    });
    bells.iter().for_each(|b| b());
}

/// Pane `sid` closed, its agent left, or it holds another session: its
/// subscribers look again, since its record may never be written again.
pub(crate) fn released(sid: u64) {
    let bells: Vec<Bell> = with(|st| st.entries.get(&sid).map(|e| e.subs.iter().map(|(_, b)| Arc::clone(b)).collect()).unwrap_or_default());
    bells.iter().for_each(|b| b());
}

/// After a sweep: `listed` says which panes the observation lists, and
/// `alive` is the judgement a subscription ends by when it is rung for
/// nothing.  An entry nobody subscribes to is let go once unlisted; the
/// subscribers of a pane that is unlisted and no longer alive are rung
/// on every sweep until they leave, which each does on its first ring
/// with nothing new.  Ringing only once is not enough: a doorbell
/// merges that ring with one for a last write, whose messages the
/// subscription sends before it waits again, and a subscriber that
/// comes after the ring would never hear it.  A pane unlisted while its
/// L3 still runs (opened after the observation, or not yet read back)
/// rings nobody: its subscription would only find it alive and wait
/// again.
pub(crate) fn panes_closed(listed: &dyn Fn(u64) -> bool, alive: &dyn Fn(u64) -> bool) {
    let unlisted: Vec<u64> = with(|st| {
        st.entries.retain(|sid, e| listed(*sid) || !e.subs.is_empty());
        st.entries.keys().filter(|sid| !listed(**sid)).copied().collect()
    });
    // the registry is read outside the lock
    let ended: Vec<u64> = unlisted.into_iter().filter(|sid| !alive(*sid)).collect();
    let bells: Vec<Bell> = with(|st| {
        let subs = ended.iter().filter_map(|sid| st.entries.get(sid)).flat_map(|e| e.subs.iter());
        subs.map(|(_, b)| Arc::clone(b)).collect()
    });
    bells.iter().for_each(|b| b());
}

/// Ring `bell` whenever pane `sid`'s conversation changes, until
/// [`unsubscribe`] with the id returned.
pub(crate) fn subscribe(sid: u64, bell: Bell) -> Result<u64, Why> {
    with(|st| {
        st.next_sub += 1;
        let id = st.next_sub;
        let e = entry(st, sid)?;
        if e.subs.len() >= SUBS {
            return Err(Why::TooMany);
        }
        if e.watch.is_none() {
            e.watch = watch(sid, &e.convo.path);
        }
        e.subs.push((id, bell));
        Ok(id)
    })
}

pub(crate) fn unsubscribe(sid: u64, id: u64) {
    with(|st| {
        if let Some(e) = st.entries.get_mut(&sid) {
            e.subs.retain(|(i, _)| *i != id);
            if e.subs.is_empty() {
                // the watch thread ends with it
                e.watch = None;
            }
        }
    });
}
