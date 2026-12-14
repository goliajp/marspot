//! What a helper's start records: everything decided before its agent
//! runs, and how that is written on a record line and read back.

use marspot_peer::control::{AgentKind, Isolation};
use marspot_peer::envelope::Mode;

/// What `started` records: everything decided before the agent runs.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Started {
    pub parent: u64,
    /// The agent that asked (`claude`, …) or `shell`.
    pub caller: String,
    pub agent: AgentKind,
    pub account: String,
    pub model: String,
    pub mode: String,
    pub isolation: Isolation,
    pub budget_min: u32,
    /// The task's first line, 120 characters at most.
    pub task_line: String,
    pub task_sha: String,
    pub label: String,
    /// A few words on the task from whoever started it.
    pub title: String,
    /// The conversation in the parent pane when it was started; None:
    /// not known then, or an older build started it.
    pub conv: Option<String>,
    /// The pane at the top of its chain of parents; None: an older
    /// build started it.
    pub root: Option<u64>,
    /// The reading of its model on its account, in percent, at which
    /// it is stopped; None: never for that (an older build, a model not
    /// weighed by what it can still use).
    pub stop_at: Option<u8>,
    /// `stop_at` keeps it off paid credits nobody chose: it is stopped
    /// as well where its account's usage has no fresh reading.
    pub held_stop: bool,
    /// The permission class its flags run it in; None: one they leave
    /// to a config marspot cannot read, or an older build started it.
    pub class: Option<Mode>,
    /// Its working directory; None: an older build started it.
    pub cwd: Option<String>,
    /// Its pane's full name when it started; empty: not known.
    pub pane: String,
    /// What was asked of its model and effort, and where what it
    /// started on came from.
    pub choice: Choice,
}

/// A helper's model and effort as asked and as started.  An older build
/// recorded none of it: every field empty.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Choice {
    pub model_asked: Option<String>,
    /// Where [`Started::model`] came from: `asked`, `allocation`,
    /// `conversation`, `pane`, `account`, `default`, `observed`;
    /// empty: not known.
    pub model_from: String,
    pub effort_asked: Option<String>,
    /// The effort on its command line; none: it was left to the agent.
    pub effort: Option<String>,
    /// Where `effort` came from: `asked`, `pane`, `default`, `flags`.
    pub effort_from: String,
    /// The role's flags, as one line; empty: none.
    pub role: String,
}

impl Choice {
    fn kv(&self, v: &mut Vec<(&'static str, String)>) {
        v.extend(self.model_asked.clone().map(|m| ("model_asked", m)));
        v.extend(Some(self.model_from.clone()).filter(|t| !t.is_empty()).map(|t| ("model_from", t)));
        v.extend(self.effort_asked.clone().map(|m| ("effort_asked", m)));
        v.extend(self.effort.clone().map(|m| ("effort", m)));
        v.extend(Some(self.effort_from.clone()).filter(|t| !t.is_empty()).map(|t| ("effort_from", t)));
        v.extend(Some(self.role.clone()).filter(|t| !t.is_empty()).map(|t| ("role", t)));
    }

    fn of(get: &dyn Fn(&str) -> Option<String>) -> Choice {
        Choice {
            model_asked: get("model_asked"),
            model_from: get("model_from").unwrap_or_default(),
            effort_asked: get("effort_asked"),
            effort: get("effort"),
            effort_from: get("effort_from").unwrap_or_default(),
            role: get("role").unwrap_or_default(),
        }
    }
}

impl Started {
    /// Whether an agent asked for it: only those go when their parent
    /// pane has had no agent for a while.
    pub fn agent_caller(&self) -> bool {
        self.caller != "shell"
    }

    /// Its arguments on a record line.
    pub fn kv(&self) -> Vec<(&'static str, String)> {
        let mut v = vec![
            ("parent", self.parent.to_string()),
            ("caller", self.caller.clone()),
            ("agent", self.agent.as_str().into()),
            ("account", self.account.clone()),
            ("model", self.model.clone()),
            ("mode", self.mode.clone()),
            ("isolation", self.isolation.as_str().into()),
            ("budget", self.budget_min.to_string()),
            ("task", self.task_line.clone()),
            ("sha256", self.task_sha.clone()),
            ("label", self.label.clone()),
        ];
        v.extend(Some(self.title.clone()).filter(|t| !t.is_empty()).map(|t| ("title", t)));
        v.extend(self.conv.clone().map(|c| ("conv", c)));
        v.extend(self.root.map(|r| ("root", r.to_string())));
        v.extend(self.stop_at.map(|p| ("stop_at", p.to_string())));
        v.extend(self.held_stop.then(|| ("stop_held", "1".to_string())));
        v.extend(self.class.map(|c| ("class", c.as_str().to_string())));
        v.extend(self.cwd.clone().map(|c| ("cwd", c)));
        v.extend(Some(self.pane.clone()).filter(|p| !p.is_empty()).map(|p| ("pane", p)));
        self.choice.kv(&mut v);
        v
    }

    /// What the arguments of a record line say, if they are whole.
    pub fn of(get: &dyn Fn(&str) -> Option<String>) -> Option<Started> {
        Some(Started {
            parent: get("parent")?.parse().ok()?,
            caller: get("caller")?,
            agent: AgentKind::parse(&get("agent")?)?,
            account: get("account").unwrap_or_default(),
            model: get("model").unwrap_or_default(),
            mode: get("mode").unwrap_or_default(),
            isolation: if get("isolation").as_deref() == Some("container") { Isolation::Container } else { Isolation::Host },
            budget_min: get("budget")?.parse().ok()?,
            task_line: get("task").unwrap_or_default(),
            task_sha: get("sha256").unwrap_or_default(),
            label: get("label").unwrap_or_default(),
            title: get("title").unwrap_or_default(),
            conv: get("conv"),
            root: get("root").and_then(|r| r.parse().ok()),
            stop_at: get("stop_at").and_then(|p| p.parse().ok()),
            held_stop: get("stop_held").is_some_and(|v| v == "1"),
            class: get("class").as_deref().and_then(Mode::parse),
            cwd: get("cwd"),
            pane: get("pane").unwrap_or_default(),
            choice: Choice::of(get),
        })
    }
}
