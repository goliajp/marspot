//! The refusal sweep as the tests drive it, and the notice minute it waits.

use super::*;

/// The sweep on a scan that bound what `plugin.last_meta` holds:
/// the sweep reads the scan's bindings, these tests set the plugin's.
pub(crate) fn sweep(plugin: &mut ClaudecodePlugin, host: &FakeHost, scan: &mut ScanResult) {
    for (sid, m) in &plugin.last_meta {
        scan.new_meta.insert(*sid, m.clone());
    }
    // what the worker reads alongside the bindings
    (scan.usage, scan.choices) = quota_inputs(&scan.new_meta);
    plugin.sweep_unusable_profiles(host, scan);
}

/// A sweep that tells a refused pane it moves, the notice's minute
/// passing, and the sweep that moves it.
pub(crate) fn sweep_after_notice(plugin: &mut ClaudecodePlugin, host: &FakeHost, scan: &mut ScanResult) {
    sweep(plugin, host, scan);
    pass_notice(plugin);
    sweep(plugin, host, scan);
}

/// Every refusal notice sent is a minute old, and the inbox took it (a
/// test pane has none).
pub(crate) fn pass_notice(plugin: &mut ClaudecodePlugin) {
    for tally in plugin.stranded.values_mut() {
        if let Some((_, at)) = tally.told.as_mut() {
            *at -= marspot_agent::sched::level2::exec::NOTICE_S;
            tally.delivered.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

pub(crate) fn stranded_plugin(meta: BindMeta, sid: u64) -> ClaudecodePlugin {
    let mut plugin = ClaudecodePlugin::new();
    plugin.shelld = Some(Arc::new(ShelldClient::new(None)));
    plugin.last_meta.insert(sid, meta);
    plugin
}
