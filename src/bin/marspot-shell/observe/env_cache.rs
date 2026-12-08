//! Environment values of agent processes, cached per process image.

use std::collections::HashMap;

use marspot_proc::{self as pidtree, ProcId, ProcRow};

use super::Observation;

/// Environment values of agent processes, one read per process image
/// and key.
///
/// The image is told by the kernel's pid version (`proc_image`), as in
/// [`ArgvCache`](super::ArgvCache): a program that execs itself in place
/// keeps its name, pid and start time, and may change its environment.
/// When the kernel gives no pid version, the values already read stand.
/// Owned by each consumer rather than shared: the claudecode worker
/// asks about `claude` processes and codex about `codex` ones, each on
/// its own thread, so a shared map would guard nothing but add a lock
/// to the main thread.  Absent values are kept too: a default profile
/// has no `CLAUDE_CONFIG_DIR`, and that answer does not change either.
#[derive(Default)]
pub struct EnvCache {
    map: HashMap<(ProcId, &'static str), (i32, Option<String>)>,
    reads: u64,
}

impl EnvCache {
    pub fn value(&mut self, row: &ProcRow, key: &'static str) -> Option<String> {
        // no pid version (exiting, or refused): what was read stands
        let image = pidtree::proc_image(row.pid);
        if let Some((was, v)) = self.map.get(&(row.id(), key))
            && image.is_none_or(|i| i == *was)
        {
            return v.clone();
        }
        let image = image?;
        self.reads += 1;
        let v = pidtree::proc_env_value(row.pid, key);
        if pidtree::proc_id(row.pid) != Some(row.id()) || pidtree::proc_image(row.pid) != Some(image) {
            return None;
        }
        self.map.insert((row.id(), key), (image, v.clone()));
        v
    }

    /// Whether every one of `keys` is already known for the image `row`
    /// runs now.
    pub fn has_all(&self, row: &ProcRow, keys: &[&'static str]) -> bool {
        let image = pidtree::proc_image(row.pid);
        keys.iter().all(|k| self.map.get(&(row.id(), *k)).is_some_and(|(was, _)| image.is_none_or(|i| i == *was)))
    }

    /// Read `keys` of `row` together, one read for the whole
    /// environment, so later `value` calls for them are answered from
    /// the cache.  False when the process is gone, not the one `row`
    /// names, or exec'd during the read.
    pub fn load(&mut self, row: &ProcRow, keys: &[&'static str]) -> bool {
        let Some(image) = pidtree::proc_image(row.pid) else { return false };
        self.reads += 1;
        let values = pidtree::proc_env_values(row.pid, keys);
        if pidtree::proc_id(row.pid) != Some(row.id()) || pidtree::proc_image(row.pid) != Some(image) {
            return false;
        }
        let values = values.unwrap_or_else(|| vec![None; keys.len()]);
        for (k, v) in keys.iter().zip(values) {
            self.map.insert((row.id(), *k), (image, v));
        }
        true
    }

    pub fn prune(&mut self, obs: &Observation) {
        self.map.retain(|(id, _), _| obs.has(*id));
    }

    /// Environment reads made so far, cached answers not counted.
    #[cfg(test)]
    pub fn reads(&self) -> u64 {
        self.reads
    }
}
