//! The badge a run wears while it works or waits.

use super::{OpRunner, PaneSessionHost, StepKind, PARKED_BADGE_EVERY, WORKING_BADGE_EVERY, WORKING_MARK};

impl OpRunner {
    /// Once a tick: send the badge when it is due.
    pub(super) fn badge_tick(&mut self, host: &dyn PaneSessionHost) {
        if let Some(b) = &self.op.badge {
            // A wire frame per pane per tick would be background creep
            // — and `on_tick` rides the redraw pump, so "per tick" is
            // 16 ms while anything is drawing.  A step that waits for
            // the user can hold that for hours.
            //
            // While a step is *working* a job's note can change, so the
            // badge is looked at often (an unchanged one sends nothing);
            // on the parked step it is re-asserted only often enough to
            // survive a core that restarted with no badges.
            let idle = matches!(
                self.op.steps.get(self.at).map(|s| &s.kind),
                Some(StepKind::AwaitUser)
            );
            // The run's own clock, not the wall's: mixing the two is
            // how the first cut of this throttle did nothing at all
            // (625 badge frames in a ten-second test — `badge_at` came
            // from `env.now()` and the comparison from
            // `SystemTime::now()`, so every tick looked overdue).
            let since = self
                .env
                .now()
                .duration_since(self.badge_at)
                .unwrap_or_default();
            let due = since >= if idle { PARKED_BADGE_EVERY } else { WORKING_BADGE_EVERY };
            if due {
                self.badge_at = self.env.now();
                let note = match self.op.steps.get(self.at).map(|s| &s.kind) {
                    Some(StepKind::AwaitJob(j)) => j.note().map(|n| format!(" {n}")),
                    _ => None,
                };
                let note = note.as_deref().unwrap_or("");
                let text = if idle { b.clone() } else { format!("{b}{note} {WORKING_MARK}") };
                host.set_badge(&text);
            }
        }
    }
}
