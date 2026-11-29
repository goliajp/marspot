//! The model each agent pane runs, as its plugin last read it, for the
//! places that name a pane's model without being that plugin: a
//! helper's title asked for `opus` reads as the `opus5.5` it runs.
//!
//! Each plugin hands over all of its panes at once, so a pane gone from
//! its scan is gone from here: the map is as large as the panes are.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use marspot_term::agent::AgentKind;

static RUNNING: Mutex<Option<HashMap<(AgentKind, u64), String>>> = Mutex::new(None);
/// Moves on every change of `RUNNING`, so a title made from it knows
/// when it is stale without comparing maps.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// `agent`'s panes and the model each runs, replacing what it said last.
pub(crate) fn running_models<'a>(agent: AgentKind, panes: impl Iterator<Item = (u64, &'a str)>) {
    let mut map = RUNNING.lock().unwrap_or_else(|p| p.into_inner());
    let map = map.get_or_insert_with(HashMap::new);
    let said: HashMap<(AgentKind, u64), &str> = panes.filter(|(_, m)| !m.is_empty()).map(|(sid, m)| ((agent, sid), m)).collect();
    let before = map.len();
    map.retain(|k, _| k.0 != agent || said.contains_key(k));
    let mut changed = map.len() != before;
    for (k, m) in said {
        if map.get(&k).map(String::as_str) != Some(m) {
            map.insert(k, m.to_string());
            changed = true;
        }
    }
    if changed {
        GENERATION.fetch_add(1, Ordering::Relaxed);
    }
}

/// The model `agent` in pane `sid` runs, if its plugin has read it.
pub(crate) fn running_model(agent: AgentKind, sid: u64) -> Option<String> {
    RUNNING.lock().unwrap_or_else(|p| p.into_inner()).as_ref()?.get(&(agent, sid)).cloned()
}

pub(crate) fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugin_replaces_only_its_own_panes() {
        // sids out of the way of any other test in the process
        running_models(AgentKind::Claude, [(9_001, "opus-5-5"), (9_002, "fable-5-2")].into_iter());
        running_models(AgentKind::Codex, [(9_003, "gpt-5.5-codex")].into_iter());
        let g = generation();
        running_models(AgentKind::Claude, [(9_001, "opus-5-5")].into_iter());
        assert!(generation() > g, "a pane gone is a change");
        assert_eq!(running_model(AgentKind::Claude, 9_001).as_deref(), Some("opus-5-5"));
        assert_eq!(running_model(AgentKind::Claude, 9_002), None);
        assert_eq!(running_model(AgentKind::Codex, 9_003).as_deref(), Some("gpt-5.5-codex"));
        let g = generation();
        running_models(AgentKind::Claude, [(9_001, "opus-5-5")].into_iter());
        assert_eq!(generation(), g, "the same again is no change");
    }
}
