//! The plugin the shell runs: it starts the worker and the table,
//! ticks, and parks all of it when the app is put away.

use marspot_term::id_hash::IdMap;
use std::sync::Arc;

use super::super::{LogLevel, Plugin, PluginError, PluginHost, PluginMetadata, PLUGIN_API_VERSION, TickDue};
use super::{rebuild, records, service, shared, tick, turn};

pub struct HelpersPlugin {
    /// Claude and kimi helpers: where their turn is, since their last stop.
    in_turn: IdMap<u64, turn::Turn>,
    /// Parents no tick watches, as none would close their helpers.
    parked_parents: tick::Parked,
}

impl HelpersPlugin {
    pub fn new() -> Self {
        Self { in_turn: IdMap::default(), parked_parents: tick::Parked::default() }
    }
}

impl Default for HelpersPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for HelpersPlugin {
    fn metadata(&self) -> PluginMetadata {
        PluginMetadata { name: "helpers", api_version: PLUGIN_API_VERSION, tick_interval_ms: 1000 }
    }

    fn start(&mut self, host: &dyn PluginHost) -> Result<(), PluginError> {
        let s = Arc::clone(shared());
        self.parked_parents = tick::Parked::default();
        let w = Arc::clone(&s);
        super::super::claudecode::with_helpers::on_account_changed(Arc::new(move || w.wake()));
        let n = rebuild::begin(&s, rebuild::live_shadows).map_err(|e| PluginError::Other(format!("helpers worker: {e}")))?;
        self.in_turn = turn::turns_at_start(&s.table());
        s.publish_turns(&self.in_turn);
        // after the table: a rebuild closes what it finds half started
        crate::pane_control::helpers_port::register(Box::new(service::Service(Arc::clone(&s))));
        host.log(LogLevel::Info, "start", &format!("{n} helpers carried over"));
        Ok(())
    }

    fn tick(&mut self, host: &dyn PluginHost) {
        tick::tick(shared(), host, &mut self.in_turn, &mut self.parked_parents);
    }

    /// Worked out each time asked: an event (a helper started, a result
    /// written, a program left a pane) changes it with no tick between.
    fn tick_due(&self) -> TickDue {
        let obs = crate::observe::shared().latest();
        let st = shared().lock();
        let no_agent = st.no_agent.keys().copied().collect();
        let over = st.batches.next_ms(&st.table);
        let (retry, closing) = (st.undelivered.waiting_on(&obs), st.closing.clone());
        // u64::MAX: the read again is queued, nothing to wait for
        let reread = st.prompt_unread.values().copied().filter(|at| *at != u64::MAX).min();
        drop(st);
        let (t, now) = (shared().table(), records::now_ms());
        let due = tick::due(&t, &no_agent, &self.parked_parents, &obs, retry, now);
        let at = |ms: Option<u64>| ms.map_or(TickDue::Event, |at| tick::at(at, now));
        let timed = tick::sooner(at(over), at(reread));
        tick::sooner(tick::sooner(due, timed), tick::gone_due(&t, &closing, &obs, now))
    }

    fn stop(&mut self, _host: &dyn PluginHost) {
        shared().park();
    }
}
