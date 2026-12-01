//! Web panes across a restart of the core: a saved slot naming a pane
//! the record (`web_pane::registry`) holds comes back as that web pane,
//! which, once its window is laid out, claims back the page madcawl's
//! host kept for it, or opens it anew where it was.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use marspot::pane::PaneBackend;
use marspot::web_pane::{registry, WebPane};

use super::*;

/// The record the last core left, each entry taken once.
fn record() -> std::sync::MutexGuard<'static, HashMap<u64, registry::Entry>> {
    static R: OnceLock<Mutex<HashMap<u64, registry::Entry>>> = OnceLock::new();
    let m = R.get_or_init(|| Mutex::new(registry::read().into_iter().map(|e| (e.session, e)).collect()));
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Web panes restored and not yet opened.
static WAITING: AtomicBool = AtomicBool::new(false);
/// A web pane was restored.
static RESUMED: AtomicBool = AtomicBool::new(false);

/// The web pane of slot `sid`, when the record holds it.
pub(crate) fn resume(sid: u64, cols: u16, rows: u16, tx: &Sender<CoreEvent>) -> Option<Pane> {
    if sid == 0 {
        return None;
    }
    let e = record().remove(&sid)?;
    registry::set(e.clone());
    WAITING.store(true, Ordering::Relaxed);
    RESUMED.store(true, Ordering::Relaxed);
    let tx = tx.clone();
    let notify = Box::new(move || {
        let _ = tx.send(CoreEvent::WebPane(sid));
    });
    lx_event!("WEB_PANE_RESUMED", "a web pane of the core before comes back", session = sid, page = e.page, url = &e.url);
    Some(Pane::new_web(WebPane::resumed(&e, cols, rows, notify)))
}

/// Whether a web pane was restored, which the dev seam takes for its own.
pub(crate) fn any_resumed() -> bool {
    RESUMED.load(Ordering::Relaxed)
}

impl CoreApp {
    /// Open the restored web panes whose windows are laid out.
    pub(crate) fn open_resumed_web_panes(&mut self) {
        if !WAITING.load(Ordering::Relaxed) {
            return;
        }
        let mut waiting = false;
        for wi in 0..self.windows.len() {
            let w = &win!(self, wi);
            let cells = if w.surfaces.is_some() { w.layout.cells.len() } else { 0 };
            let awaits = |p: &Pane| matches!(p.session(), PaneBackend::Web(web) if web.awaits_open());
            let at: Vec<usize> = w.panes.iter().enumerate().filter(|(_, p)| awaits(p)).map(|(i, _)| i).collect();
            for idx in at {
                match idx < cells {
                    true => self.open_web_at(wi, idx),
                    false => waiting = true,
                }
            }
        }
        WAITING.store(waiting, Ordering::Relaxed);
    }
}
