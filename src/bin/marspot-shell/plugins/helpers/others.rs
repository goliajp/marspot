//! The agent sessions a new helper shares its directory with.

use marspot_peer::json::Value;

/// Agent sessions already in `cwd`, by full name, but `skip`.
pub(super) fn others_in(cwd: &str, skip: &[String]) -> Vec<Value> {
    let entries = marspot_peer::peers::live_entries();
    let panes = marspot_peer::panes::live(&entries);
    let mut out: Vec<String> = Vec::new();
    for e in entries.iter().filter(|e| e.cwd.as_deref() == Some(cwd)) {
        let name = match marspot_peer::panes::of_pid(&panes, e.pid) {
            Some(p) => p.base.as_ref().zip(p.code).map_or_else(|| p.name.clone(), |(b, c)| format!("{b}#{c}")),
            None => e.name.clone().unwrap_or_default(),
        };
        if !name.is_empty() && !skip.contains(&name) && !out.contains(&name) {
            out.push(name);
        }
    }
    out.into_iter().map(Value::from).collect()
}
