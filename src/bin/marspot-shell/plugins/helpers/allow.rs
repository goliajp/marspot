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
    /// Does not touch permission, takes a value, and is carried over
    /// when marspot starts the agent again in the same pane (an account
    /// switch, a restore, a kept pane opened again); `many`: the agent
    /// reads every word up to the next flag as one more value.
    Carried { many: bool },
}

/// codex config keys that do not touch permission.
const CODEX_KEYS: [&str; 4] = ["model", "model_reasoning_effort", "model_reasoning_summary", "model_verbosity"];

fn flag(agent: AgentKind, name: &str) -> Option<Flag> {
    use Flag::{Carried, Choice, Config, Fewer, Neutral};
    let value = Neutral { takes: true };
    Some(match (agent, name) {
        (AgentKind::Claude, "--append-system-prompt" | "--append-system-prompt-file" | "--system-prompt-file") => Carried { many: false },
        (AgentKind::Claude, "--add-dir" | "--mcp-config") => Carried { many: true },
        // a role's (see `role`): given as one, never as mode words
        (AgentKind::Claude, "--settings" | "--setting-sources") => Carried { many: false },
        // leaves out MCP servers; marspot's own come by --mcp-config
        (AgentKind::Claude, "--strict-mcp-config") => Neutral { takes: false },
        (AgentKind::Claude, "--model" | "--fallback-model") => value,
        (AgentKind::Claude, "--verbose") => Neutral { takes: false },
        (AgentKind::Claude, "--permission-mode") => Choice { asks: &["default", "plan"], fewer: &["acceptEdits", "dontAsk", "bypassPermissions"] },
        (AgentKind::Claude, "--dangerously-skip-permissions" | "--allow-dangerously-skip-permissions") => Fewer,
        (AgentKind::Codex, "--add-dir") => Carried { many: false },
        (AgentKind::Codex, "-m" | "--model" | "-i" | "--image") => value,
        (AgentKind::Codex, "--search" | "--full-auto") => Neutral { takes: false },
        (AgentKind::Codex, "-a" | "--ask-for-approval") => Choice { asks: &["untrusted", "on-request", "on-failure"], fewer: &["never"] },
        (AgentKind::Codex, "-s" | "--sandbox") => Choice { asks: &["read-only", "workspace-write"], fewer: &["danger-full-access"] },
        (AgentKind::Codex, "--yolo" | "--dangerously-bypass-approvals-and-sandbox") => Fewer,
        (AgentKind::Codex, "-c" | "--config") => Config,
        (AgentKind::Gemini, "--include-directories") => Carried { many: true },
        (AgentKind::Gemini, "-m" | "--model") => value,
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
        let (name, inline) = split(w);
        let Some(kind) = flag(agent, name) else { return Err(not_allowed(agent, w)) };
        let mut value = || inline.or_else(|| it.next()).ok_or_else(|| bad(format!("the {} flag {name} needs a value", agent.as_str())));
        match kind {
            // a value after a flag that takes none is no spelling it knows
            Flag::Neutral { takes: false } | Flag::Fewer if inline.is_some() => return Err(not_allowed(agent, w)),
            Flag::Neutral { takes: false } => {}
            // a helper's MCP servers are marspot's: a config of the caller's
            // could bring in tools whose effect on its class is not known
            Flag::Carried { .. } if name == "--mcp-config" => return Err(not_allowed(agent, w)),
            // a settings file can hold permission rules and hooks: what it
            // does to the class is read from the file, by `role`
            Flag::Carried { .. } if matches!(name, "--settings" | "--setting-sources") => {
                return Err(bad(format!(
                    "the claude flag {name} is not given in a helper's mode: give the helper a role instead (settings, setting_sources, strict_mcp), \
                     which marspot reads against the parent's permission class and merges with its own hooks"
                )));
            }
            Flag::Neutral { takes: true } | Flag::Carried { .. } => {
                value()?;
            }
            Flag::Fewer if cap == Mode::Bypass => {}
            Flag::Fewer => return Err(fewer(agent, w, parent)),
            Flag::Choice { asks, fewer: less } => {
                let v = value()?;
                let shown = format!("{name} {v}");
                if agent == AgentKind::Claude && name == "--permission-mode" && v == "auto" {
                    return Err(switched_off(&shown));
                }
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

/// Remove the reasoning override from validated host Codex flags. The shared
/// daemon applies it to the bound thread before its first task.
pub(crate) fn take_effort(words: &mut Vec<String>) -> Option<String> {
    let mut kept = Vec::with_capacity(words.len());
    let mut effort = None;
    let mut args = std::mem::take(words).into_iter();
    while let Some(word) = args.next() {
        let (name, inline) = split(&word);
        let kind = flag(AgentKind::Codex, name);
        let takes_value = matches!(kind, Some(Flag::Config | Flag::Choice { .. } | Flag::Carried { .. } | Flag::Neutral { takes: true }));
        let next = (takes_value && inline.is_none()).then(|| args.next()).flatten();
        if matches!(kind, Some(Flag::Config))
            && let Some((key, value)) = inline.or(next.as_deref()).and_then(|v| v.split_once('='))
            && key.trim() == "model_reasoning_effort"
        {
            effort = Some(value.trim_matches('"').to_string());
            continue;
        }
        kept.push(word);
        kept.extend(next);
    }
    *words = kept;
    effort
}

/// The flags of `words` that are carried over when marspot starts an
/// `agent` again in the same pane, as `flag value` pairs, one pair per
/// value; every other word is passed over.  `words` is the agent's
/// argv after its program, read as the agent reads it: a flag of
/// several values takes the words up to the next flag, and nothing
/// after `--` is a flag.
pub(crate) fn carried(agent: AgentKind, words: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let w = &words[i];
        i += 1;
        if w == "--" {
            break;
        }
        let (name, inline) = split(w);
        let Some(Flag::Carried { many }) = flag(agent, name) else { continue };
        let mut values: Vec<&str> = Vec::new();
        match inline {
            Some(v) => values.push(v),
            None if i < words.len() => {
                values.push(&words[i]);
                i += 1;
                while many && i < words.len() && !words[i].starts_with('-') {
                    values.push(&words[i]);
                    i += 1;
                }
            }
            None => {}
        }
        // no setting sources at all is a value, the others' empty one is not
        for v in values.into_iter().filter(|v| !v.is_empty() || name == "--setting-sources") {
            out.extend([name.to_string(), v.to_string()]);
        }
    }
    out
}

/// `words` given over the control socket as the flags an `agent` is
/// started again with, as `flag value` pairs; refused unless every word
/// is a carried flag or one of its values.  A permission flag, codex's
/// `-c` and every flag not listed are refused by name.
pub(crate) fn carried_given(agent: AgentKind, words: &[String]) -> Result<Vec<String>, String> {
    let mut i = 0;
    while i < words.len() {
        let (name, inline) = split(&words[i]);
        let Some(Flag::Carried { many }) = flag(agent, name).filter(|_| !matches!(name, "--settings" | "--setting-sources")) else {
            return Err(format!("{:?} is not a flag marspot keeps for {}: only {} are", words[i], agent.as_str(), carried_names(agent)));
        };
        i += 1;
        if inline.is_none() {
            if i >= words.len() {
                return Err(format!("{name} needs a value"));
            }
            i += 1;
            while many && i < words.len() && !words[i].starts_with('-') {
                i += 1;
            }
        }
    }
    Ok(carried(agent, words))
}

/// The flags marspot keeps for `agent`, for a refusal.
pub(crate) fn carried_names(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::Claude => "--append-system-prompt, --append-system-prompt-file, --system-prompt-file, --mcp-config and --add-dir",
        AgentKind::Codex => "--add-dir",
        AgentKind::Gemini => "--include-directories",
        // kimi writes its title over its own argv, so none can be read back
        AgentKind::Kimi => "none",
    }
}

fn split(w: &str) -> (&str, Option<&str>) {
    match w.split_once('=') {
        Some((f, v)) if f.starts_with("--") => (f, Some(v)),
        _ => (w, None),
    }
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
        AgentKind::Claude => {
            "--model, --add-dir, --append-system-prompt, --append-system-prompt-file, --system-prompt-file, --fallback-model, --verbose, \
             --strict-mcp-config, --permission-mode default|plan"
        }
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

/// claude's own `auto` permission mode, refused under every parent.
fn switched_off(what: &str) -> Reject {
    bad(format!(
        "the claude flag {what} is not allowed in a helper's mode: claude's auto permission mode is switched off by the owner's decision; \
         use the parent pane's class instead (leave mode out to follow it, or use ask)"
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
