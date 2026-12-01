//! A web pane a core restores from the record (`registry`) the core it
//! replaced left: it claims back the page the host kept, or opens it
//! anew at its address and offset; and a closed pane leaving the record.

use super::{hub, registry, WebPane};

impl WebPane {
    /// The pane of record `e`; `notify` as for `new`.
    pub fn resumed(e: &registry::Entry, cols: u16, rows: u16, notify: Box<dyn Fn() + Send + Sync>) -> WebPane {
        let mut p = WebPane::new(e.session, e.url.clone(), cols, rows, notify);
        p.resume = Some((e.page, e.scroll));
        p
    }

    /// The address the pane was opened at.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Whether the pane waits to be opened at the size its window gives it.
    pub fn awaits_open(&self) -> bool {
        self.wake.is_none() && self.resume.is_some()
    }
}

impl Drop for WebPane {
    fn drop(&mut self) {
        registry::remove(self.id);
        // the compositor thread writes the record down
        hub::poke();
    }
}
