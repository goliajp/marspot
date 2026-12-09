//! One look at a pane's gemini: its processes, home, directory and
//! command line, and the model it started with.

use std::path::Path;
use std::time::{Duration, SystemTime};

use super::pane::{argv_facts, root_from};
use super::{model, GeminiPlugin, Seen};
use crate::observe::{Proc, Session};
use crate::plugins::pidtree::ProcId;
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

/// Is this argv the gemini CLI?
///
/// Two shapes.  The standalone build is an executable called `gemini`.
/// An npm install is `node` running a script called `gemini` (the bin
/// link) or `gemini.js` (what the link resolves to once gemini
/// relaunches itself); the script is the first argument that is not a
/// node flag.  Both names must match exactly, so a helper such as
/// `gemini-helper` is not taken for the agent.
pub(super) fn argv_is_gemini(argv: &[String]) -> bool {
    let base = |s: &str| s.rsplit('/').next().unwrap_or(s).to_string();
    let Some(argv0) = argv.first().map(|a| base(a)) else { return false };
    match argv0.as_str() {
        "gemini" => true,
        "node" => argv[1..]
            .iter()
            .find(|a| !a.starts_with('-'))
            .is_some_and(|script| matches!(base(script).as_str(), "gemini" | "gemini.js")),
        _ => false,
    }
}

/// Is this descendant the gemini CLI?
pub fn looks_like_gemini(d: &pidtree::ProcRow) -> bool {
    pidtree::proc_argv(d.pid).is_some_and(|argv| argv_is_gemini(&argv))
}

pub(crate) fn is_gemini(p: &Proc) -> bool {
    p.argv.as_deref().is_some_and(argv_is_gemini)
}

/// The gemini a pane is running, and the process of it doing the work.
///
/// Bound by the rule in [`Session::agent`](crate::observe::Session::agent):
/// the gemini in front of the pane.  One that runs under another
/// program, an agent or not, is that program's tool and is left alone.
/// gemini relaunches itself as a child of the same name, so the one in
/// front normally has a second under it; they are one agent, bound once.
pub(in crate::plugins) fn agent_in(s: &crate::observe::Session) -> Option<(&Proc, pidtree::ProcId)> {
    let outer = s.agent(is_gemini)?;
    let descendants = &s.descendants;
    let mut worker = outer;
    while let Some(child) = descendants.iter().find(|p| p.row.ppid == worker.row.pid && is_gemini(p)) {
        worker = child;
    }
    Some((outer, worker.row.id()))
}

/// A child the worker starts this long after itself is a tool's run;
/// the ones it starts with are its MCP servers, which live as long as
/// it does.
const TOOL_AFTER_US: u64 = 10_000_000;

/// Does gemini's worker have a tool's process under it?
pub(super) fn tool_running(s: &Session, worker: ProcId) -> bool {
    s.descendants.iter().any(|p| p.row.ppid == worker.pid && !is_gemini(p) && p.row.start_us > worker.start_us + TOOL_AFTER_US)
}
