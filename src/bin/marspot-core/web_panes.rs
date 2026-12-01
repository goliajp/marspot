//! Web panes in the core: opening one (the sandbox's dev seam for now),
//! taking what the compositor thread published, handing its picture to
//! the frame and telling it when that frame has finished.

use std::sync::atomic::{AtomicBool, Ordering};

use marspot::pane::PaneBackend;
use marspot::render_metal::pass_parts::WebImage;
use marspot::web_pane::{Opening, WebPane};
use objc2::Message;

use super::*;

#[path = "web_dev.rs"]
mod web_dev;
#[path = "web_entry.rs"]
mod web_entry;
#[path = "web_input.rs"]
mod web_input;
#[path = "web_resume.rs"]
mod web_resume;
pub(super) use web_resume::resume;

/// The dev seam opens its pane once per process.
static DEV_OPENED: AtomicBool = AtomicBool::new(false);

/// Answer the shell's ping.  The one it sends right before it replaces
/// the core is answered once the web pane record is written down: the
/// writer thread writes it and then hands the ping back to this loop as
/// an ordinary one, so this thread never touches the file system.
pub(super) fn ping(events: &Sender<CoreEvent>, nonce: u32, retire: bool, to_ack: &mut Vec<(MsgType, Vec<u8>)>) {
    if !retire {
        return to_ack.push((MsgType::Pong, marspot::shell_proto::encode_pong(nonce)));
    }
    let events = events.clone();
    marspot::web_pane::registry::write_then(Box::new(move || {
        let _ = events.send(CoreEvent::Ping(nonce, false));
    }));
}

/// Where the page of pane `i` goes: where a terminal's text would, below
/// the title strip and inside the padding the pane's outline is drawn
/// over, at whole device pixels.
pub(super) fn page_rect(layout: &Layout, i: usize) -> Option<(f64, f64, f64, f64)> {
    let c = layout.cells.get(i)?;
    let pad = layout.padding;
    let (x, y) = ((c.x + pad).ceil(), (c.y_top + layout.cell_title_h + pad).ceil());
    let (right, bottom) = ((c.x + c.w - pad).floor(), (c.y_top + c.h - pad).floor());
    Some((x, y, right - x, bottom - y))
}

impl CoreApp {
    /// Dev seam (`MARSPOT_DEV_WEB_PANE=<file URL>`): once the first
    /// window is laid out, open one web pane in it on that page.  For
    /// the sandbox only (see `web_pane::dev_url`).
    pub(super) fn dev_drive_web_pane(&mut self) {
        let Some(url) = marspot::web_pane::dev_url() else { return };
        if DEV_OPENED.load(Ordering::Relaxed) || web_resume::any_resumed() || self.windows.is_empty() {
            return self.dev_web_script_play();
        }
        let laid_out = !win!(self, 0).panes.is_empty() && !win!(self, 0).layout.cells.is_empty();
        if !laid_out || win!(self, 0).surfaces.is_none() {
            return;
        }
        DEV_OPENED.store(true, Ordering::Relaxed);
        self.open_web_pane(0, url.to_owned());
        self.dev_web_script_start();
    }

    /// Add a web pane for `url` to window `wi`, focused, and open it at
    /// the size the layout gives it; whether a pane was added.
    pub(super) fn open_web_pane(&mut self, wi: usize, url: String) -> bool {
        if self.window_full(wi) {
            return false;
        }
        let id = match allocate_next_session_id() {
            Ok(id) => id,
            Err(e) => {
                lx_warn!("web_pane.no_id", &e.to_string());
                return false;
            }
        };
        let tx = self.event_tx.clone();
        let notify = Box::new(move || {
            let _ = tx.send(CoreEvent::WebPane(id));
        });
        let pane = Pane::new_web(WebPane::new(id, url.clone(), 80, 24, notify));
        let w = &mut win!(self, wi);
        w.panes.push(pane);
        w.focused_idx = w.panes.len() - 1;
        // a column more when the grid is full, so the page has a cell
        if w.panes.len() > w.grid_cols * w.grid_rows {
            w.grid_cols += 1;
        }
        self.rebuild_layout(wi);
        let idx = win!(self, wi).panes.len() - 1;
        self.open_web_at(wi, idx);
        // a core taking over finds the pane in its slot
        self.save_session_state();
        true
    }

    /// Open the web pane at `idx` of window `wi` at the size the layout
    /// gives it.
    pub(super) fn open_web_at(&mut self, wi: usize, idx: usize) {
        let Some((_, _, pw, ph)) = page_rect(&win!(self, wi).layout, idx) else {
            return lx_warn!("web_pane.no_cell", "the layout gave the web pane no cell", index = idx);
        };
        let scale = (marspot::layout::density() * 100.0).round() as u32;
        let socket = marspot_term::paths::state_root().join(marspot::web_pane::HOST_SOCKET);
        let device = self.renderer.device().retain();
        if let PaneBackend::Web(web) = win!(self, wi).panes[idx].session_mut() {
            let (id, url) = (web.id(), web.url().to_owned());
            lx_event!("WEB_PANE_OPEN", "opening a web pane", session = id, url = &url, width_px = pw, height_px = ph, scale = scale);
            web.open(socket, Opening { url, px: (pw, ph), scale }, device);
        }
        win!(self, wi).needs_render = true;
    }

    /// The compositor thread published something for web pane `id`.
    pub(super) fn web_pane_note(&mut self, id: u64) {
        for w in self.windows.iter_mut() {
            for p in w.panes.iter_mut() {
                if let PaneBackend::Web(web) = p.session_mut()
                    && web.id() == id
                    && web.refresh()
                {
                    lx_info!("web_pane.note", &web.note().to_string(), session = id);
                    w.needs_render = true;
                }
            }
        }
        self.web_said(id);
    }

    /// The pictures of window `wi`'s web panes, into the frame about to
    /// be drawn.  Reuses the renderer's list, so a frame allocates
    /// nothing for it.
    pub(super) fn collect_web_images(&mut self, wi: usize, cells: usize) {
        self.renderer.web_images.clear();
        let w = &mut win!(self, wi);
        for (i, p) in w.panes.iter_mut().enumerate().take(cells) {
            let PaneBackend::Web(web) = p.session_mut() else { continue };
            let (Some((x, y, pw, ph)), Some(im)) = (page_rect(&w.layout, i), web.image()) else { continue };
            // a pane made smaller than its page shows the page's top left
            let (dw, dh) = (f64::from(im.width).min(pw).max(0.0), f64::from(im.height).min(ph).max(0.0));
            self.renderer.web_images.push(WebImage {
                texture: im.texture.clone(),
                rect: [x as f32, y as f32, dw as f32, dh as f32],
                uv1: [(dw / f64::from(im.width)) as f32, (dh / f64::from(im.height)) as f32],
            });
        }
    }

    /// Window `wi`'s frame, written to surface `surface`, has finished.
    pub(super) fn web_frames_finished(&mut self, wi: usize, surface: u32) {
        let w = &mut win!(self, wi);
        for (i, p) in w.panes.iter_mut().enumerate() {
            let PaneBackend::Web(web) = p.session_mut() else { continue };
            let Some(d) = web.frame_finished() else { continue };
            let Some((x, y, pw, ph)) = page_rect(&w.layout, i) else { continue };
            let (iw, ih) = d.size;
            lx_event!(
                "WEB_PANE_DRAWN",
                "a frame showing a web pane's page finished",
                session = web.id(),
                seq = d.seq,
                surface_id = surface,
                x = x,
                y = y,
                width = f64::from(iw).min(pw),
                height = f64::from(ih).min(ph),
                scale = marspot::layout::density(),
                scroll_x = d.scrolled.0,
                scroll_y = d.scrolled.1
            );
        }
    }
}

#[cfg(test)]
#[path = "web_ping_tests.rs"]
mod ping_tests;
