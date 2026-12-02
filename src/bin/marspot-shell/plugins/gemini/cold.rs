//! Putting gemini back in panes whose session process started afresh,
//! on the session each pane last ran (`plugins::cold_resume`).

use marspot_term::id_hash::IdSet;

use super::GeminiPlugin;
use crate::observe::Observation;
use crate::plugins::cold_resume::Bound;
use crate::plugins::PluginHost;

impl GeminiPlugin {
    pub(super) fn cold_tick(&mut self, host: &dyn PluginHost, obs: &Observation) {
        let bound: Vec<Bound> = self
            .panes
            .iter()
            .filter_map(|(sid, p)| Some(Bound { sid: *sid, session: p.session.clone()?, home: p.root.to_str()?.to_string(), cwd: p.cwd.clone(), model: p.model.clone() }))
            .collect();
        let with: IdSet<u64> = self.panes.keys().copied().collect();
        self.cold.tick(host, obs, &bound, &with);
    }
}
