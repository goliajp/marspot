//! The plugin as it starts: nothing seen, nothing kept yet.

use super::*;

impl ClaudecodePlugin {
    pub fn new() -> Self {
        Self {
            initialised: false,
            shelld: None,
            last_mapping: IdMap::default(),
            last_meta: IdMap::default(),
            last_model: IdMap::default(),
            last_vetoes: IdMap::default(),
            host_load: marspot::host_load::load1,
            stranded: IdMap::default(),
            moved_at: IdMap::default(),
            rebalanced: IdMap::default(),
            rebalance_said: IdMap::default(),
            boundaries: Default::default(),
            heads_up: heads_up::Ledger::default(),
            leave: Default::default(),
            unjudged: IdSet::default(),
            refused: seen::Seen::default(),
            fable_need: fable_need::Marks::default(),
            picks: Default::default(),
            rules: Default::default(),
            alloc_view: None,
            alloc_moved: Default::default(),
            day_left: marspot_agent::sched::drive::day::DayLeft::NONE,
            dormant: Vec::new(),
            armed: IdSet::default(),
            held: IdMap::default(),
            wake_ends: Default::default(),
            cpu_samples: IdMap::default(),
            blocked_reason: IdMap::default(),
            focused_sid: None,
            monitors: IdMap::default(),
            monitor_unsupported: false,
            worker: None,
            scan_req_tx: None,
            scan_res_rx: None,
            scan_inflight: false,
            quiet: Default::default(),
            cold: Default::default(),
            relaunch: Default::default(),
        }
    }
}
