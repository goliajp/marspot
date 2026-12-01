//! The model a freshly started pane shows in its banner, read off its
//! screen while its transcript cannot say yet.

use std::time::{Duration, Instant};

use super::*;

impl WorkerCtx {
    /// The model a **freshly started** pane is on, read off its own
    /// screen.
    ///
    /// A session names its model in the transcript only from the first
    /// assistant turn onward — records 1..10 are `mode`,
    /// `permission-mode`, attachments, none of which carry it
    /// (checked on a live file 2026-08-11).  So between opening a pane
    /// and its first answer the transcript genuinely cannot say, and
    /// the badge showed a bare `P1` for as long as the user took to
    /// type — which reads as "marspot has not noticed this pane".
    ///
    /// But claude prints it, in the banner, in the first frame:
    ///
    /// ```text
    /// Claude Code v2.1.227
    /// Opus 5 (1M context) with high effort · Claude Max
    /// ```
    ///
    /// The pane's own screen is therefore the earliest source there
    /// is, and `pane_read` already knows how to replay a bytelog into
    /// a grid.  Read only while the model is unknown — the transcript
    /// takes over the moment it has one, and a fresh session's bytelog
    /// is small, so the replay this costs is a young pane's alone.
    pub(super) fn model_from_banner(&mut self, sid: u64) -> Option<ModelBadge> {
        // A pane that never shows a banner (not claude at all, screen
        // already scrolled past it) must not buy a replay every scan,
        // so attempts are rate-limited.  But the interval keys off the
        // bytelog's size rather than being one number, because the two
        // cases the limit serves are opposites: the pane that has just
        // opened is exactly the one we most want to read, and its log
        // is a few KB, so replaying it costs almost nothing.  A flat
        // 30 s meant a first attempt landing a moment before claude
        // painted its banner left the badge model-less for the next
        // half minute — the whole window in which the user is looking
        // at a freshly opened pane.
        const BANNER_RETRY: Duration = Duration::from_secs(30);
        const YOUNG_RETRY: Duration = Duration::from_secs(3);
        /// A log this small is a pane that has barely started; the
        /// replay is bounded by it, so frequent retries are bounded
        /// too.
        const YOUNG_BYTELOG: u64 = 256 * 1024;
        let dir = marspot_term::paths::sessions_dir().join(sid.to_string());
        // How much the log holds, which the replay was going to read anyway.
        let young = marspot_term::bytelog::stream_len(&dir)
            .map(|n| n <= YOUNG_BYTELOG)
            .unwrap_or(false);
        let retry = if young { YOUNG_RETRY } else { BANNER_RETRY };
        let now = Instant::now();
        if let Some(&t) = self.banner_tried.get(&sid)
            && now.duration_since(t) < retry {
                return None;
            }
        self.banner_tried.insert(sid, now);
        let screen = marspot::pane_read::screen(sid, 0).ok()?;
        parse_banner_model(&screen)
    }
}
