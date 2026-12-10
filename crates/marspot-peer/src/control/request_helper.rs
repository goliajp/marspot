//! The `helper.*` requests: start an agent in a shadow pane under a
//! pane, list them, stop them, give one more time.

use super::{Args, bad};
use crate::control::{ErrorCode, Reject};
use crate::json::Value;

/// The longest task a helper is given.
pub const MAX_TASK_BYTES: usize = 64 * 1024;
pub const DEFAULT_BUDGET_MIN: u32 = 30;
pub const MAX_BUDGET_MIN: u32 = 360;

/// The agent command lines a helper can run.
pub use marspot_term::agent::AgentKind;

/// Whether `s` is shaped as `agent` names a conversation: a lowercase
/// or uppercase uuid, after `session_` for kimi.  Nothing else that no
/// helper was seen in goes on an agent's command line, where a word
/// starting with `-` would be read as a flag.
pub fn is_conversation_id(agent: AgentKind, s: &str) -> bool {
    let uuid = match agent {
        AgentKind::Kimi => s.strip_prefix("session_"),
        _ => Some(s),
    };
    uuid.is_some_and(|u| u.len() == 36 && u.bytes().enumerate().all(|(i, b)| if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { b.is_ascii_hexdigit() }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Isolation {
    Host,
    Container,
}

impl Isolation {
    pub fn as_str(self) -> &'static str {
        match self {
            Isolation::Host => "host",
            Isolation::Container => "container",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct HelperStartArgs {
    pub agent: AgentKind,
    pub task: String,
    pub cwd: Option<String>,
    pub parent: Option<String>,
    pub model: Option<String>,
    /// The account profile number; none picks one.
    pub profile: Option<u8>,
    pub isolation: Isolation,
    /// `auto`, `ask`, or flags passed to the command line as they are.
    pub mode: Option<String>,
    /// Go on with a conversation rather than start one.
    pub resume: Option<Resume>,
    pub budget_minutes: u32,
    /// A short label for people.
    pub name: Option<String>,
    /// A few words on the task, shown under the caller's pane.
    pub title: Option<String>,
    /// The reading of its model, in percent, at which it is stopped;
    /// none for what the account's other panes leave it.
    pub stop_at: Option<u8>,
    /// The reasoning effort it runs at; none leaves it to marspot.
    pub effort: Option<String>,
    /// The settings a Claude helper starts with besides marspot's own.
    pub role: Role,
}

/// What a Claude helper loads at start: a settings file of the
/// caller's, which of claude's own settings files it reads, and
/// whether MCP servers other than marspot's are left out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Role {
    /// An absolute path to a JSON settings file.
    pub settings: Option<String>,
    /// Of `user`, `project`, `local`; none: all of them, as claude's
    /// default; empty: none.
    pub setting_sources: Option<Vec<String>>,
    pub strict_mcp: bool,
}

impl Role {
    pub fn is_empty(&self) -> bool {
        *self == Role::default()
    }
}

/// The effort levels an agent's command line takes: claude's and
/// codex's together; which ones an agent takes is checked where it
/// starts.
pub const EFFORTS: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];
pub const SETTING_SOURCES: [&str; 3] = ["user", "project", "local"];

/// `effort` checked as a level.
pub fn effort_of(v: Option<String>) -> Result<Option<String>, String> {
    match v.map(|e| e.trim().to_ascii_lowercase()).filter(|e| !e.is_empty()) {
        Some(e) if !EFFORTS.contains(&e.as_str()) => Err(format!("`effort` is one of {}", EFFORTS.join(", "))),
        e => Ok(e),
    }
}

/// `setting_sources` as claude's comma list: each of user, project and
/// local at most once; empty for none.
pub fn setting_sources_of(v: &str) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for s in v.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if !SETTING_SOURCES.contains(&s) {
            return Err(format!("{s:?} is not a setting source: they are user, project and local"));
        }
        if !out.iter().any(|o| o == s) {
            out.push(s.to_string());
        }
    }
    Ok(out)
}

/// `settings` checked as a path: absolute, and of a length a command
/// line takes.
pub fn settings_path_of(v: Option<String>) -> Result<Option<String>, String> {
    match v.filter(|p| !p.trim().is_empty()) {
        Some(p) if !p.starts_with('/') || p.len() > 4096 || p.contains(['\n', '\0']) => Err("`settings` is the absolute path of a JSON settings file".into()),
        p => Ok(p),
    }
}

impl HelperStartArgs {
    /// Whether it goes on with a conversation.
    pub fn resumes(&self) -> bool {
        self.resume.is_some()
    }
}

/// Which conversation a helper goes on with.
#[derive(Clone, Debug, PartialEq)]
pub enum Resume {
    /// That of the one helper of its agent in `cwd` there is; the newest
    /// conversation there when there is none.
    Last,
    /// That of the helper of this name, or this conversation id.
    From(String),
}

/// `helper.extend`: more minutes for a helper's budget.
#[derive(Clone, Debug, PartialEq)]
pub struct HelperExtend {
    pub name: String,
    pub minutes: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum HelperStop {
    /// A helper by its pane's full name (or id).
    Name(String),
    /// Every helper under the caller's pane.
    All,
}

pub(super) fn start(a: &Args) -> Result<HelperStartArgs, Reject> {
    let agent = a.str("agent")?.ok_or_else(|| bad("`agent` is required: claude, codex, gemini or kimi"))?;
    let agent = AgentKind::parse(&agent).ok_or_else(|| bad("`agent` is one of claude, codex, gemini, kimi"))?;
    let task = a.str("task")?.filter(|t| !t.trim().is_empty()).ok_or_else(|| bad("`task` is required"))?;
    if task.len() > MAX_TASK_BYTES {
        return Err(Reject::new(ErrorCode::LimitBytes, format!("{} bytes; a task is at most 64 KiB", task.len())));
    }
    let isolation = match a.str("isolation")?.as_deref() {
        None | Some("host") => Isolation::Host,
        Some("container") => Isolation::Container,
        Some(_) => return Err(bad("`isolation` is host or container")),
    };
    let resume = match a.str("resume")?.as_deref().map(str::trim) {
        None | Some("") => None,
        Some("last") => Some(Resume::Last),
        Some(r) if r.len() <= 200 && !r.starts_with('-') && r.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:#@".contains(c)) => Some(Resume::From(r.to_string())),
        Some(_) => return Err(bad("`resume` is \"last\", a helper's name or a conversation id")),
    };
    let profile = match a.0.get("profile") {
        None | Some(Value::Null) => None,
        Some(Value::Num(n)) if n.fract() == 0.0 && (1.0..=255.0).contains(n) => Some(*n as u8),
        Some(Value::Str(s)) => Some(s.trim_start_matches(['P', 'p']).parse::<u8>().map_err(|_| bad("`profile` is a profile number"))?),
        Some(_) => return Err(bad("`profile` is a profile number")),
    };
    let stop_at = match a.uint("stop_at")? {
        None => None,
        Some(p @ 1..=100) => Some(p as u8),
        Some(_) => return Err(bad("`stop_at` is a percentage from 1 to 100")),
    };
    let budget_minutes = a.uint("budget_minutes")?.map_or(DEFAULT_BUDGET_MIN, |m| m.clamp(1, MAX_BUDGET_MIN as u64) as u32);
    let effort = effort_of(a.str("effort")?).map_err(bad_owned)?;
    let setting_sources = a.str("setting_sources")?.map(|s| setting_sources_of(&s)).transpose().map_err(bad_owned)?;
    let role = Role { settings: settings_path_of(a.str("settings")?).map_err(bad_owned)?, setting_sources, strict_mcp: a.bool("strict_mcp", false)? };
    Ok(HelperStartArgs {
        agent,
        task,
        cwd: a.str("cwd")?,
        parent: a.str("parent")?,
        model: a.str("model")?.filter(|m| !m.trim().is_empty()),
        profile,
        isolation,
        mode: a.str("mode")?.filter(|m| !m.trim().is_empty()),
        resume,
        budget_minutes,
        name: a.str("name")?.filter(|n| !n.trim().is_empty()),
        title: a.str("title")?.filter(|t| !t.trim().is_empty()),
        stop_at,
        effort,
        role,
    })
}

fn bad_owned(why: String) -> Reject {
    Reject::new(ErrorCode::BadRequest, why)
}

/// One of the `helper.*` ops, by its name.
pub(super) fn op(name: &str, a: &Args) -> Result<super::Op, Reject> {
    use super::Op;
    Ok(match name {
        "helper.start" => Op::HelperStart(start(a)?),
        "helper.list" => Op::HelperList { all: a.bool("all", false)? },
        "helper.stop" => Op::HelperStop(stop(a)?),
        _ => Op::HelperExtend(extend(a)?),
    })
}

fn extend(a: &Args) -> Result<HelperExtend, Reject> {
    let name = a.str("name")?.or(a.str("target")?).filter(|n| !n.trim().is_empty()).ok_or_else(|| bad("give the helper's `name`"))?;
    match a.uint("minutes")? {
        Some(m) if (1..=u64::from(MAX_BUDGET_MIN)).contains(&m) => Ok(HelperExtend { name, minutes: m as u32 }),
        _ => Err(bad(format!("`minutes` is a number of minutes from 1 to {MAX_BUDGET_MIN}"))),
    }
}

pub(super) fn stop(a: &Args) -> Result<HelperStop, Reject> {
    if a.bool("all", false)? {
        return Ok(HelperStop::All);
    }
    match a.str("name")?.or(a.str("target")?) {
        Some(n) if !n.trim().is_empty() => Ok(HelperStop::Name(n)),
        _ => Err(bad("give the helper's `name`, or `all:true`")),
    }
}

/// The arguments of a `helper.start` back to JSON pairs.
pub(super) fn start_json(h: &HelperStartArgs) -> Vec<(String, Value)> {
    let mut kv: Vec<(String, Value)> = vec![("agent".into(), h.agent.as_str().into()), ("task".into(), h.task.as_str().into())];
    let mut opt = |k: &str, v: &Option<String>| {
        if let Some(v) = v {
            kv.push((k.into(), v.as_str().into()));
        }
    };
    opt("cwd", &h.cwd);
    opt("parent", &h.parent);
    opt("model", &h.model);
    opt("mode", &h.mode);
    opt("name", &h.name);
    opt("title", &h.title);
    opt("effort", &h.effort);
    opt("settings", &h.role.settings);
    if let Some(p) = h.profile {
        kv.push(("profile".into(), i64::from(p).into()));
    }
    kv.push(("isolation".into(), h.isolation.as_str().into()));
    match &h.resume {
        Some(Resume::Last) => kv.push(("resume".into(), "last".into())),
        Some(Resume::From(r)) => kv.push(("resume".into(), r.as_str().into())),
        None => {}
    }
    kv.push(("budget_minutes".into(), i64::from(h.budget_minutes).into()));
    if let Some(p) = h.stop_at {
        kv.push(("stop_at".into(), i64::from(p).into()));
    }
    if let Some(s) = &h.role.setting_sources {
        kv.push(("setting_sources".into(), s.join(",").into()));
    }
    if h.role.strict_mcp {
        kv.push(("strict_mcp".into(), true.into()));
    }
    kv
}

pub(super) fn stop_json(s: &HelperStop) -> Vec<(String, Value)> {
    match s {
        HelperStop::All => vec![("all".into(), true.into())],
        HelperStop::Name(n) => vec![("name".into(), n.as_str().into())],
    }
}

pub(super) fn extend_json(e: &HelperExtend) -> Vec<(String, Value)> {
    vec![("name".into(), e.name.as_str().into()), ("minutes".into(), i64::from(e.minutes).into())]
}
