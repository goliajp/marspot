//! The flags a helper may be given as its mode: only those known to keep
//! it at or below its parent's class.  A flag that touches permission in
//! a way not listed here (tool lists, settings files, config keys, a
//! profile), or one not known at all, is refused by name: what it would
//! do to the helper's class cannot be told from this side.

use marspot_peer::control::{AgentKind, ErrorCode, Reject};
use marspot_peer::envelope::Mode;

/// What a flag is to a helper's class.
enum Flag {
    /// Does not touch permission; `takes`: a value follows.
    Neutral { takes: bool },
    /// Runs the agent with fewer prompts than its mode that asks: only
    /// under a parent of the bypass class.
    Fewer,
    /// Its value names the mode: `asks` keep the agent asking, `fewer`
    /// ask less and go only under a bypass parent.
    Choice { asks: &'static [&'static str], fewer: &'static [&'static str] },
    /// codex's `-c key=value`: only the keys listed go.
    Config,
}

/// codex config keys that do not touch permission.
const CODEX_KEYS: [&str; 4] = ["model", "model_reasoning_effort", "model_reasoning_summary", "model_verbosity"];

fn flag(agent: AgentKind, name: &str) -> Option<Flag> {
    use Flag::{Choice, Config, Fewer, Neutral};
    let value = Neutral { takes: true };
    Some(match (agent, name) {
        (AgentKind::Claude, "--model" | "--add-dir" | "--append-system-prompt" | "--fallback-model") => value,
        (AgentKind::Claude, "--verbose") => Neutral { takes: false },
        (AgentKind::Claude, "--permission-mode") => Choice { asks: &["default", "plan"], fewer: &["acceptEdits", "auto", "dontAsk", "bypassPermissions"] },
        (AgentKind::Claude, "--dangerously-skip-permissions" | "--allow-dangerously-skip-permissions") => Fewer,
        (AgentKind::Codex, "-m" | "--model" | "--add-dir" | "-i" | "--image") => value,
        (AgentKind::Codex, "--search" | "--full-auto") => Neutral { takes: false },
        (AgentKind::Codex, "-a" | "--ask-for-approval") => Choice { asks: &["untrusted", "on-request", "on-failure"], fewer: &["never"] },
        (AgentKind::Codex, "-s" | "--sandbox") => Choice { asks: &["read-only", "workspace-write"], fewer: &["danger-full-access"] },
        (AgentKind::Codex, "--yolo" | "--dangerously-bypass-approvals-and-sandbox") => Fewer,
        (AgentKind::Codex, "-c" | "--config") => Config,
        (AgentKind::Gemini, "-m" | "--model" | "--include-directories") => value,
        (AgentKind::Gemini, "-s" | "--sandbox") => Neutral { takes: false },
        (AgentKind::Gemini, "--approval-mode") => Choice { asks: &["default", "plan"], fewer: &["auto_edit", "yolo"] },
        (AgentKind::Gemini, "-y" | "--yolo") => Fewer,
        (AgentKind::Kimi, "-m" | "--model") => value,
        // `--yolo` still asks before a risky command, but less than without it
        (AgentKind::Kimi, "--auto" | "--yolo" | "-y" | "--yes") => Fewer,
        _ => return None,
    })
}

/// Refused unless every word of `words`, the flags given as the mode of
/// an `agent` helper whose parent's class is `parent`, keeps it at or
/// below that class.  `contained`: in a container, where codex's sandbox
/// is always the container's and its approvals alone tell its class.
pub(super) fn check(agent: AgentKind, words: &[String], parent: Option<Mode>, contained: bool) -> Result<(), Reject> {
    let cap = parent.unwrap_or(Mode::Prompting);
    let mut it = words.iter().map(String::as_str);
    while let Some(w) = it.next() {
        let (name, inline) = match w.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v)),
            _ => (w, None),
        };
        let Some(kind) = flag(agent, name) else { return Err(not_allowed(agent, w)) };
        let mut value = || inline.or_else(|| it.next()).ok_or_else(|| bad(format!("the {} flag {name} needs a value", agent.as_str())));
        match kind {
            // a value after a flag that takes none is no spelling it knows
            Flag::Neutral { takes: false } | Flag::Fewer if inline.is_some() => return Err(not_allowed(agent, w)),
            Flag::Neutral { takes: false } => {}
            Flag::Neutral { takes: true } => {
                value()?;
            }
            Flag::Fewer if cap == Mode::Bypass => {}
            Flag::Fewer => return Err(fewer(agent, w, parent)),
            Flag::Choice { asks, fewer: less } => {
                let v = value()?;
                let shown = format!("{name} {v}");
                // the container is codex's sandbox: its own is always off there
                let boxed = contained && agent == AgentKind::Codex && matches!(name, "-s" | "--sandbox");
                if boxed && v != FULL {
                    return Err(bad(format!("codex's own sandbox cannot start in a container ({shown}): leave its sandbox out, the container is the sandbox")));
                }
                if !(boxed || asks.contains(&v) || (less.contains(&v) && cap == Mode::Bypass)) {
                    return Err(if less.contains(&v) { fewer(agent, &shown, parent) } else { not_allowed(agent, &shown) });
                }
            }
            Flag::Config => {
                let kv = value()?;
                let key = kv.split_once('=').map_or(kv, |(k, _)| k).trim();
                if !CODEX_KEYS.contains(&key) {
                    return Err(not_allowed(agent, &format!("{name} {key}=…")));
                }
            }
        }
    }
    if agent == AgentKind::Codex && contained && words.iter().any(|w| w == "--full-auto") {
        return Err(bad("codex's own sandbox cannot start in a container (--full-auto): leave its sandbox out, the container is the sandbox".into()));
    }
    Ok(())
}

/// codex's sandbox that runs everything it is asked to.
pub(super) const FULL: &str = "danger-full-access";

/// Refused when a codex command line runs without approvals in a sandbox
/// other than none: the peer bus would read it as asking, which it never
/// does.
pub(super) fn codex_matched(approval: Option<&str>, sandbox: Option<&str>) -> Result<(), Reject> {
    match (approval, sandbox) {
        (Some("never"), s) if s != Some(FULL) => Err(bad(format!(
            "the codex flags -a never with sandbox {} are not allowed in a helper's mode: without approvals the helper runs only with -s {FULL}, \
             under a parent that runs without permission prompts",
            s.unwrap_or("unsaid")
        ))),
        _ => Ok(()),
    }
}

fn bad(why: String) -> Reject {
    Reject::new(ErrorCode::BadRequest, why)
}

fn not_allowed(agent: AgentKind, what: &str) -> Reject {
    let known = match agent {
        AgentKind::Claude => "--model, --add-dir, --append-system-prompt, --fallback-model, --verbose, --permission-mode default|plan",
        AgentKind::Codex => "-m, --add-dir, -i, --search, --full-auto, -a untrusted|on-request|on-failure, -s read-only|workspace-write, -c model*=…",
        AgentKind::Gemini => "-m, --include-directories, -s, --approval-mode default|plan",
        AgentKind::Kimi => "-m",
    };
    bad(format!(
        "the {} flag {what} is not allowed in a helper's mode: only flags known to keep a helper at or below its parent's permission class are \
         ({known}, and under a parent that runs without permission prompts those that ask less)",
        agent.as_str()
    ))
}

fn fewer(agent: AgentKind, what: &str, parent: Option<Mode>) -> Reject {
    raise(agent, &format!("the flag {what}"), parent)
}

/// The refusal of `what` for an `agent` helper, which would ask less
/// than its parent of class `parent`.
pub(super) fn raise(agent: AgentKind, what: &str, parent: Option<Mode>) -> Reject {
    let parent = match parent {
        Some(_) => "asks for permission",
        None => "runs in a permission class marspot cannot read",
    };
    bad(format!(
        "{what} would run the {} helper with fewer permission prompts than its parent pane, which {parent}: a helper never runs \
         with more permission than the pane that started it; leave mode out to follow the parent, or use ask",
        agent.as_str()
    ))
}
