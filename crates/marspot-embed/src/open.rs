//! `Embed::open`: take the root, find the sessions on it, attach to the
//! ones still running and start the resident ones that are not.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64};

use crate::accounts::Shared;
use crate::error::Error;
use crate::helper_types::EndWhy;
use crate::events::Events;
use crate::inner::{Inner, Job, Live, Table};
use crate::kq::Kq;
use crate::meta::Meta;
use crate::root::{self, Root};
use crate::types::{Event, Restore, SessionBinary, SessionId, State};
use crate::{Config, Embed};

pub(crate) fn open(cfg: Config) -> Result<Embed, Error> {
    let root = Root::new(cfg.state_root)?;
    let lock = root::lock(&root)?;
    root::write_owner(&root)?;
    let bin = session_binary(&cfg.session_binary);
    link_current(&root, &bin)?;
    let limits = cfg.limits.capped();
    let accounts = Shared::open(cfg.accounts_root, &cfg.host)?;
    let inner = Inner {
        host: cfg.host,
        inbox: Mutex::new(crate::host_inbox::Store::open(&root, limits.inbox_messages, u64::from(limits.inbox_bytes))?),
        root,
        bin,
        limits,
        accounts,
        events: Events::new()?,
        kq: Kq::new()?,
        table: Mutex::new(Table::default()),
        stop: AtomicBool::new(false),
        tickets: AtomicU64::new(0),
        jobs: Default::default(),
        wakeups: AtomicU64::new(0),
        diverts: Mutex::new(Vec::new()),
        inbox_wake: crate::accept::Wake::new()?,
    };
    let lost = attach_all(&inner)?;
    {
        let mut t = inner.table();
        let image = crate::watch::image_of(&inner);
        t.image = image;
        for live in t.sessions.values_mut() {
            live.asked_image = image;
        }
        t.image_watch = inner.bin.parent().and_then(|d| inner.kq.watch_path(d).ok());
        t.exe_watch = std::env::current_exe().ok().and_then(|p| inner.kq.watch_path(&p).ok());
        t.restoring.extend(lost.iter().copied());
    }
    crate::helper_dirs::sweep(&inner.root, std::time::SystemTime::now());
    let embed = Embed::assemble(inner, lock)?;
    // restores keep their accounts and need no readings, so a pass
    // (seconds per account) does not hold them up; queued helpers may
    // be placed automatically, so they wait for it
    for id in lost {
        embed.inner.queue(Job::Restore(id));
    }
    embed.inner.queue(Job::Poll);
    embed.inner.queue(Job::StartQueued);
    Ok(embed)
}

/// The installed app's session binary, or the one the host named.
fn session_binary(b: &SessionBinary) -> PathBuf {
    match b {
        SessionBinary::Fixed(p) => p.clone(),
        SessionBinary::FollowApp => marspot_term::paths::default_state_root().join("binaries/current/marspot-session"),
    }
}

/// A session moves to `binaries/current/` of its own root on an
/// update, so that name leads to the binary the host follows.
fn link_current(root: &Root, bin: &Path) -> std::io::Result<()> {
    let link = root.current_session_bin();
    if std::fs::read_link(&link).is_ok_and(|to| to == bin) {
        return Ok(());
    }
    std::fs::create_dir_all(link.parent().expect("a parent"))?;
    let tmp = link.with_extension("link");
    let _ = std::fs::remove_file(&tmp);
    std::os::unix::fs::symlink(bin, &tmp)?;
    std::fs::rename(&tmp, &link)
}

/// Attach to each recorded session whose process runs; returns the
/// resident ones to start again.  A helper whose process is gone ended
/// while the host was away, or was queued and never started; any other
/// session is forgotten.
fn attach_all(inner: &Inner) -> std::io::Result<Vec<u64>> {
    let mut lost = Vec::new();
    for meta in crate::meta::all(&inner.root) {
        let id = meta.id.0;
        if attach(inner, meta.clone())? {
            continue;
        }
        if meta.resident {
            lost.push(id);
        } else if meta.helper.is_some() {
            helper_gone(inner, meta);
        } else {
            let l3 = crate::l3::read_entry(&inner.root, id).map_or(0, |e| e.pid);
            crate::l3::forget(&inner.root, id);
            inner.release(meta.id, l3);
            inner.emit(Event::SessionState { s: meta.id, state: State::Gone, tag: None });
        }
    }
    Ok(lost)
}

/// A helper whose process is not there: never started (no session
/// directory was ever made for it) is queued again; started, it ended
/// while the host was away, `Done` when it left a result.
fn helper_gone(inner: &Inner, meta: Meta) {
    let id = meta.id.0;
    if !inner.root.session_dir(id).exists() {
        let q = crate::helper_queue::Queued::again(inner, meta);
        crate::helper_queue::push(inner, &mut inner.table(), q);
        return;
    }
    let why = if crate::helper_dirs::read_result(inner, id).is_some() { EndWhy::Done } else { EndWhy::Lost };
    let screen = crate::helper_dirs::last_screen(inner, id);
    crate::helpers::ended(inner, &meta, why, screen);
}

/// False when the saved session could not be reattached.
fn attach(inner: &Inner, meta: Meta) -> std::io::Result<bool> {
    let id = meta.id.0;
    if let Some(e) = crate::l3::read_entry(&inner.root, id) {
        crate::l3::reap(e.pid);
    }
    let Some(entry) = crate::l3::live_entry(&inner.root, id) else { return Ok(false) };
    let Ok(control) = crate::l3::attach(&entry) else { return Ok(false) };
    // a process can exit after the handshake, including while we wait
    // for the account lock; the watcher starts after attach_all
    match inner.kq.watch_exit(entry.pid) {
        Ok(()) => (),
        Err(e) if e.raw_os_error() == Some(marspot_sys::ESRCH) => return Ok(false),
        Err(e) => return Err(e),
    }
    // a running session keeps its account; a lease that cannot be
    // written does not cost the session
    if let Err(e) = inner.accounts.keep(&meta, entry.pid) {
        let _ = crate::root::log_fact(&inner.root, &format!("lease-not-kept\t{id}\t{e}"));
    }
    let mut live = Live::new(meta, entry.pid, None, control, entry.build);
    inner.watch_session_io(&mut live);
    let mut t = inner.table();
    (live.state, live.agent_up) = crate::claude::state(&live.meta, &mut t.prompts);
    inner.emit(Event::SessionRestored { s: SessionId(id), how: Restore::Reattached });
    inner.state_event(SessionId(id), &live);
    t.sessions.insert(id, live);
    Ok(true)
}
