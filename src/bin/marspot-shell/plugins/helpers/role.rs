//! A Claude helper's role: a settings file of the caller's, which of
//! claude's own settings files it reads, and whether MCP servers other
//! than marspot's are left out.
//!
//! The caller's file is never passed to claude as it is.  marspot reads
//! it against the parent's permission class, then writes the helper's
//! own `settings.json` in its directory: the caller's keys, plus, when
//! the account's file is not read (`setting_sources` without `user`),
//! what marspot keeps there for every claude (its hooks, the status
//! line that reports the model and effort, cross-session delivery).
//! Without those the helper's turns, messages and model would go unseen,
//! so a role that would leave them out is refused, never started.

use std::io::Read;
use std::path::Path;

use marspot_peer::control::{ErrorCode, Reject, Role};
use marspot_peer::envelope::Mode;
use marspot_peer::json::{self, Value};

/// The largest settings file a role may name.
const MAX_BYTES: u64 = 256 * 1024;

/// Keys no role sets, whatever its parent's class: marspot sets them on
/// every claude, or they would turn off what it relies on, or they act
/// on the whole account rather than the helper, or they would run the
/// helper on credentials other than its account's, where the model
/// marspot reports for it may not be the one that answers.
const REFUSED: [(&str, &str); 12] = [
    ("statusLine", "marspot's status line reports the helper's model and effort"),
    ("crossSessionInbound", "marspot keeps it at accept so the helper's messages are delivered"),
    ("disableAllHooks", "it turns off marspot's hooks and status line, which report the helper's turn ends, messages, model and effort"),
    ("allowManagedHooksOnly", "it leaves out marspot's hooks, which report the helper's turn ends and messages"),
    ("cleanupPeriodDays", "it is the account's: claude deletes the conversation records older than it, which every pane on the account shares"),
    ("model", "give the helper's model as its `model`"),
    ("effortLevel", "give the helper's effort as its `effort`"),
    ("apiKeyHelper", CREDENTIALS),
    ("awsAuthRefresh", CREDENTIALS),
    ("awsCredentialExport", CREDENTIALS),
    ("forceLoginMethod", CREDENTIALS),
    ("forceLoginOrgUUID", CREDENTIALS),
];

const CREDENTIALS: &str = "a helper runs on its account's credentials, so that the model marspot reports for it is the one that answers";

/// Whether a role's `env` may not set `k`: it picks the model, the effort
/// or the endpoint and credentials claude runs on, which marspot names
/// and reports itself.
fn env_refused(k: &str) -> bool {
    k.starts_with("ANTHROPIC_")
        || k.starts_with("CLAUDE_CODE_USE_")
        || matches!(
            k,
            "CLAUDE_CODE_SUBAGENT_MODEL" | "CLAUDE_CODE_EFFORT_LEVEL" | "MAX_THINKING_TOKENS" | "CLAUDE_CODE_OAUTH_TOKEN" | "CLAUDE_CONFIG_DIR"
        )
}

/// Keys known not to touch permission, the only ones a role may set
/// under a parent that asks for permission.  `enabledPlugins` is not
/// one: a plugin turned on brings hooks and tools, and one turned off
/// takes its hooks away, among them PreToolUse hooks that block a
/// command the parent pane runs under.  Which plugin carries hooks is
/// read from its install, which can change under a running helper, so
/// no plugin is turned on or off under such a parent.
const NEUTRAL: [&str; 5] = ["outputStyle", "alwaysThinkingEnabled", "language", "includeCoAuthoredBy", "spinnerTipsEnabled"];

/// A role read and checked, before the helper's directory exists.
#[derive(Debug)]
pub(in crate::plugins::helpers) struct Prepared {
    /// The helper's own settings, when it needs a file.
    settings: Option<Value>,
    sources: Option<Vec<String>>,
    strict: bool,
}

/// `role` read and checked for a helper on the account under `home`,
/// its parent being of class `parent`; None for no role.  `hook`: the
/// command marspot's Claude Code hooks run, None when marspot-peer is
/// not installed.
pub(in crate::plugins::helpers) fn prepare(role: &Role, home: &Path, parent: Option<Mode>, hook: Option<&str>) -> Result<Option<Prepared>, Reject> {
    if role.is_empty() {
        return Ok(None);
    }
    let mut v = match &role.settings {
        Some(p) => read(Path::new(p))?,
        None => Value::Obj(Vec::new()),
    };
    check(&v, role, parent)?;
    let keeps_user = role.setting_sources.as_ref().is_none_or(|s| s.iter().any(|s| s == "user"));
    if !keeps_user {
        add_ours(&mut v, home, hook)?;
    }
    let settings = (role.settings.is_some() || !keeps_user).then_some(v);
    Ok(Some(Prepared { settings, sources: role.setting_sources.clone(), strict: role.strict_mcp }))
}

/// The flags of a prepared role for the helper whose directory is
/// `dir`, its settings file written there.
pub(in crate::plugins::helpers) fn write(p: &Prepared, dir: &Path) -> Result<Vec<String>, Reject> {
    let mut out = Vec::new();
    if let Some(v) = &p.settings {
        let file = dir.join("settings.json");
        std::fs::write(&file, crate::plugins::peerbus::claude_hooks::pretty(v)).map_err(|e| Reject::new(ErrorCode::Internal, e.to_string()))?;
        out.extend(["--settings".to_string(), file.to_string_lossy().into_owned()]);
    }
    if let Some(s) = &p.sources {
        out.extend(["--setting-sources".to_string(), s.join(",")]);
    }
    if p.strict {
        out.push("--strict-mcp-config".into());
    }
    Ok(out)
}

/// How a role is recorded: the caller's file and the flags besides it.
pub(in crate::plugins::helpers) fn summary(role: &Role) -> String {
    let mut parts = Vec::new();
    parts.extend(role.settings.as_ref().map(|s| format!("settings={s}")));
    parts.extend(role.setting_sources.as_ref().map(|s| format!("setting_sources={}", s.join(","))));
    if role.strict_mcp {
        parts.push("strict_mcp".into());
    }
    parts.join(" ")
}

fn bad(why: String) -> Reject {
    Reject::new(ErrorCode::BadRequest, why)
}

/// The caller's file: a JSON object, opened once.
fn read(path: &Path) -> Result<Value, Reject> {
    let shown = path.display();
    let failed = |e: std::io::Error| bad(format!("the role's settings file {shown}: {e}"));
    let file = std::fs::File::open(path).map_err(failed)?;
    let meta = file.metadata().map_err(failed)?;
    let mut text = String::new();
    // a file that grew past the limit after its size was read is cut at
    // one byte over, which the length check below refuses
    if meta.is_file() {
        file.take(MAX_BYTES + 1).read_to_string(&mut text).map_err(failed)?;
    }
    if !meta.is_file() || text.len() as u64 > MAX_BYTES {
        return Err(bad(format!("the role's settings file {shown} is not a file of at most 256 KiB")));
    }
    match json::parse(&text) {
        Ok(v @ Value::Obj(_)) => Ok(v),
        Ok(_) => Err(bad(format!("the role's settings file {shown} is not a JSON object"))),
        Err(e) => Err(bad(format!("the role's settings file {shown} is not JSON: {e}"))),
    }
}

/// Refused when the role names a key no role sets or hooks not in the
/// shape of Claude Code's, or, under a parent that asks for permission
/// (or whose class is not known), anything that could let the helper
/// ask less: a key not known to be neutral, or one of claude's settings
/// files left out, whose deny rules would go with it.
fn check(v: &Value, role: &Role, parent: Option<Mode>) -> Result<(), Reject> {
    let Value::Obj(kv) = v else { return Ok(()) };
    if let Some(k) = repeated(v) {
        return Err(bad(format!(
            "the role's settings repeat the key {k}: marspot reads its first copy and claude its last, so the file is refused"
        )));
    }
    for (k, _) in kv {
        if let Some((_, why)) = REFUSED.iter().find(|(o, _)| o == k) {
            return Err(bad(format!("a role's settings may not set {k}: {why}")));
        }
    }
    match v.get("env") {
        Some(Value::Obj(env)) => {
            if let Some((k, _)) = env.iter().find(|(k, _)| env_refused(k)) {
                return Err(bad(format!("a role's env may not set {k}: marspot names the helper's model and effort and {CREDENTIALS}")));
            }
        }
        Some(_) => return Err(bad("the role's env is not an object of variable names".into())),
        None => {}
    }
    if v.get("hooks").is_some_and(|h| !hooks_shaped(h)) {
        return Err(bad("the role's hooks are not shaped as Claude Code's: an object of event names, each an array of entries".into()));
    }
    if parent == Some(Mode::Bypass) {
        return Ok(());
    }
    let class = match parent {
        Some(_) => "asks for permission",
        None => "runs in a permission class marspot cannot read",
    };
    let refuse = |what: String| bad(format!("{what} could run the claude helper with fewer permission prompts than its parent pane, which {class}: a helper never runs with more permission than the pane that started it"));
    if let Some(k) = kv.iter().map(|(k, _)| k).find(|k| !NEUTRAL.contains(&k.as_str())) {
        return Err(refuse(format!("the role's settings key {k}")));
    }
    if let Some(s) = role.setting_sources.as_ref().filter(|s| s.len() < marspot_peer::control::request::helper::SETTING_SOURCES.len()) {
        return Err(refuse(format!("reading only the setting sources {:?}", s.join(","))));
    }
    Ok(())
}

/// A key that appears twice in one object anywhere in `v`.  marspot's
/// reader keeps every copy and acts on the first, Claude Code on the
/// last, so a repeated key would be checked in one copy and used in the
/// other.
fn repeated(v: &Value) -> Option<&str> {
    match v {
        Value::Obj(kv) => {
            let mut seen = std::collections::HashSet::new();
            kv.iter().find(|(k, _)| !seen.insert(k.as_str())).map(|(k, _)| k.as_str()).or_else(|| kv.iter().find_map(|(_, x)| repeated(x)))
        }
        Value::Arr(xs) => xs.iter().find_map(repeated),
        _ => None,
    }
}

/// `hooks` as Claude Code reads them, and as marspot's entries can be
/// added to: an object of events, each an array of objects.
fn hooks_shaped(h: &Value) -> bool {
    let Value::Obj(events) = h else { return false };
    events.iter().all(|(_, l)| matches!(l, Value::Arr(es) if es.iter().all(|e| matches!(e, Value::Obj(_)))))
}

/// What marspot keeps in the account's settings file for every claude,
/// put into `v`: its hooks, the account's status line, delivery of
/// other sessions' messages.  Refused without marspot-peer to run the
/// hooks: the helper's turn end and its messages would never be seen.
fn add_ours(v: &mut Value, home: &Path, hook: Option<&str>) -> Result<(), Reject> {
    let Some(hook) = hook else {
        let why = "marspot-peer is not installed, so a claude helper that does not read the account's settings (setting_sources without user) \
                   would run without marspot's hooks: its turn end and messages would go unseen. Install marspot, or keep the user setting source";
        return Err(Reject::new(ErrorCode::NotSupported, why));
    };
    crate::plugins::peerbus::claude_hooks::add_ours(v, hook);
    let account = std::fs::read_to_string(home.join("settings.json")).ok().and_then(|t| json::parse(&t).ok());
    if let Some(line) = account.as_ref().and_then(|a| a.get("statusLine")) {
        v.set("statusLine", line.clone());
    }
    v.set("crossSessionInbound", "accept".into());
    Ok(())
}

#[cfg(test)]
#[path = "role_tests.rs"]
mod tests;
