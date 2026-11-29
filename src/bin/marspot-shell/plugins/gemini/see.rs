//! One look at a pane's gemini: its processes, home, directory and
//! command line, and the model it started with.

use std::path::Path;
use std::time::{Duration, SystemTime};

use super::pane::{argv_facts, root_from};
use super::{agent_in, model, GeminiPlugin, Seen};
use crate::plugins::pidtree;

impl GeminiPlugin {
    pub(super) fn see(&mut self, s: &crate::observe::Session, user_home: &Path) -> Option<Seen> {
        let shell_pid = s.entry.shell_child_pid;
        if shell_pid <= 0 {
            return None;
        }
        let (outer, worker) = agent_in(s)?;
        // one read per process: its environment does not change
        let root = root_from(self.env.value(&outer.row, "GEMINI_CLI_HOME"), user_home);
        let cwd = pidtree::proc_cwd(outer.row.pid);
        let args = argv_facts(outer.argv.as_deref().unwrap_or_default());
        let started = SystemTime::UNIX_EPOCH + Duration::from_micros(outer.row.start_us);
        if !self.starts.has(outer.row.id()) {
            let mut env = |key: &'static str| self.env.value(&outer.row, key);
            let (system_settings, system_defaults) =
                model::system_paths(env("GEMINI_CLI_SYSTEM_SETTINGS_PATH"), env("GEMINI_CLI_SYSTEM_DEFAULTS_PATH"));
            let launch = model::Launch {
                flag: args.model.clone(),
                env: env("GEMINI_MODEL"),
                root: root.clone(),
                cwd: cwd.clone(),
                started,
                system_settings,
                system_defaults,
            };
            self.starts.resolve(outer.row.id(), launch);
        }
        Some(Seen {
            sid: s.entry.id,
            shell_pid,
            gemini: outer.row.id(),
            worker,
            started,
            root,
            cwd: cwd.map(|c| c.to_string_lossy().into_owned()),
            args,
        })
    }
}
