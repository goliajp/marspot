//! claude's folder trust dialog in a pane marspot started claude in: a
//! kept pane, or one `pane.open` opened.  Only a starter that asked for it
//! (`trust_dir`) has the dialog answered, once, and only when it asks
//! about exactly that pane's directory; every answer goes into the
//! control audit log.  Without the opt-in the pane waits and the starter
//! is told once.  No other dialog, and no other directory, is answered.
//! Each watch is a thread of its own that sleeps on quiet waits in the
//! pane, for a bounded time.

use marspot_term::id_hash::IdMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use marspot_peer::control::AgentKind;

use crate::pane_control::helpers_port::{Waited, with_port};
use crate::plugins::helpers::dialogs::{Ask, Look, Press, look};

/// How long after the start a watch looks for the dialog.
const WATCH_FOR: Duration = Duration::from_secs(120);
/// A screen still this long is read.
const STILL_MS: u32 = 1_500;
/// Watches at most at once, of all panes.
const MAX_WATCHES: usize = 32;

/// The watch in charge of each pane.
static WATCHED: Mutex<Option<Watched>> = Mutex::new(None);

#[derive(Default)]
struct Watched {
    /// pane -> (generation, may answer)
    panes: IdMap<u64, (u64, bool)>,
    next: u64,
}

impl Watched {
    /// The generation of a new watch of `sid`, or None when the one in
    /// charge stays: a watch that may answer replaces one that may not
    /// (the pane was kept again with --trust-dir while the first still
    /// waited); anything else is dropped.
    fn admit(&mut self, sid: u64, allow: bool) -> Option<u64> {
        match self.panes.get(&sid) {
            Some(&(_, old)) if old || !allow => return None,
            None if self.panes.len() >= MAX_WATCHES => return None,
            _ => {}
        }
        self.next += 1;
        self.panes.insert(sid, (self.next, allow));
        Some(self.next)
    }

    fn current(&self, sid: u64, generation: u64) -> bool {
        self.panes.get(&sid).is_some_and(|&(g, _)| g == generation)
    }

    fn release(&mut self, sid: u64, generation: u64) {
        if self.current(sid, generation) {
            self.panes.remove(&sid);
        }
    }
}

/// Who started claude in the pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum By {
    Keeper,
    Open,
}

pub(crate) struct Watch {
    pub sid: u64,
    pub dir: PathBuf,
    /// The starter asked for the dialog to be answered.
    pub allow: bool,
    /// The pane told when the dialog is left; None: nobody to tell.
    pub starter: Option<u64>,
    pub by: By,
}

/// What a still screen calls for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// claude is past its first screens.
    Done,
    /// Nothing yet, or a screen that is not ours to answer.
    Wait,
    Press(Press),
    /// The trust dialog, not ours to answer: the starter is told.
    Tell,
}

pub(crate) fn step(screen: &str, input: Option<&str>, dir: &Path, allow: bool) -> Step {
    match look(AgentKind::Claude, screen, input) {
        Look::Input => Step::Done,
        Look::Ask(d) if d.ask == Ask::Trust => {
            if allow && d.is_about(dir) {
                Step::Press(d.press())
            } else {
                Step::Tell
            }
        }
        _ => Step::Wait,
    }
}

/// Start watching pane `w.sid`; nothing when the watch in charge stays
/// (see [`Watched::admit`]) or too many are.
pub(crate) fn watch(w: Watch) {
    let Some(generation) = WATCHED.lock().unwrap().get_or_insert_with(Watched::default).admit(w.sid, w.allow) else {
        return;
    };
    let sid = w.sid;
    let spawned = marspot_term::threads::Builder::new().name("kept-trust".into()).spawn(move || {
        run(&w, generation);
        release(w.sid, generation);
    });
    if let Err(e) = spawned {
        release(sid, generation);
        marspot::lx_warn!("kept.trust_not_watched", &format!("pane {sid}: {e}"));
    }
}

fn release(sid: u64, generation: u64) {
    if let Some(w) = WATCHED.lock().unwrap().as_mut() {
        w.release(sid, generation);
    }
}

/// A newer watch of the pane took over.
fn superseded(sid: u64, generation: u64) -> bool {
    WATCHED.lock().unwrap().as_ref().is_none_or(|w| !w.current(sid, generation))
}

fn run(w: &Watch, generation: u64) {
    let end = Instant::now() + WATCH_FOR;
    let (mut since, mut entered) = (None, false);
    loop {
        if superseded(w.sid, generation) {
            return;
        }
        let screen = marspot::pane_read::screen(w.sid, 0).unwrap_or_default();
        let input = marspot::pane_read::composer_box(w.sid).ok().flatten();
        match step(&screen, input.as_deref(), &w.dir, w.allow) {
            Step::Done => return,
            Step::Tell => return tell(w),
            Step::Press(p) => {
                // one Enter, ever: a dialog still up after it is the person's
                if entered {
                    return;
                }
                match with_port(None, |port| port.send_keys(w.sid, p.bytes())) {
                    Some(Ok(pos)) => since = Some(pos),
                    other => {
                        let why = other.and_then(Result::err).map_or("no socket yet".to_string(), |r| r.message);
                        return audit(w, &format!("key not sent: {why}"));
                    }
                }
                if p == Press::Enter {
                    entered = true;
                    audit(w, "answered");
                }
            }
            Step::Wait => {}
        }
        match with_port(None, |port| port.wait_quiet(w.sid, STILL_MS, since, end)) {
            Some(Ok(Waited::Met { pos })) => since = Some(pos),
            Some(Ok(Waited::Timeout)) if Instant::now() < end => std::thread::sleep(Duration::from_secs(1)),
            _ => return,
        }
    }
}

fn audit(w: &Watch, result: &str) {
    let dir = w.dir.display().to_string();
    with_port(None, |p| p.audit("pane.trust_dir", w.sid, &dir, result));
    marspot::lx_info!("kept.trust", &format!("pane {}: {result}: {dir}", w.sid));
}

/// What the starter is told of pane `code` left at the dialog.
pub(crate) fn told(by: By, allow: bool, code: &str, dir: &str) -> String {
    match (by, allow) {
        (By::Keeper, false) => format!("kept pane #{code} is waiting at the folder trust dialog for {dir}: answer it in the pane, or keep the pane again with --trust-dir"),
        (By::Keeper, true) => format!("kept pane #{code} is waiting at the folder trust dialog, which asks about another directory than {dir}; it was not answered"),
        (By::Open, _) => format!("pane #{code} is waiting at the folder trust dialog, which asks about another directory than {dir}; it was not answered"),
    }
}

fn tell(w: &Watch) {
    let code = marspot_term::pane_code::code_for(w.sid).map_or_else(|_| w.sid.to_string(), |c| c.to_string());
    let body = told(w.by, w.allow, &code, &w.dir.display().to_string());
    let sent = w.starter.filter(|s| *s != w.sid).ok_or_else(|| "no starter pane".to_string()).and_then(|s| to_inbox(s, &body));
    match sent {
        Ok(()) => audit(w, "waiting at the trust dialog, starter told"),
        Err(e) => {
            audit(w, &format!("waiting at the trust dialog, starter not told: {e}"));
            marspot::lx_warn!("kept.trust_waiting", &body);
        }
    }
}

/// `body` into the inbox of the agent running in pane `starter`.
fn to_inbox(starter: u64, body: &str) -> Result<(), String> {
    let entries = marspot_peer::peers::live_entries();
    let obs = crate::observe::shared().fresh(crate::observe::INTERVAL);
    let socket = crate::plugins::helpers::inbox_of::in_pane(&entries, &obs, starter).ok_or_else(|| format!("no agent inbox in pane {starter}"))?;
    marspot_peer::inbox::write(&socket, &crate::plugins::claudecode::heads_up::frame_line(&socket, body))
}

#[cfg(test)]
#[path = "trust_tests.rs"]
mod tests;
