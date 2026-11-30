//! The permission flags a helper starts with and the class they run it
//! in.  A helper never runs with more permission than the pane that
//! started it: under a parent of the bypass class it may run without
//! approvals, under any other parent, or one whose class cannot be told,
//! it runs in its agent's mode that asks.  Mode `auto` follows the
//! parent; `ask` and flags given as the mode may lower that, never raise
//! it.  The flags always name the class, so what the user's own config
//! says does not decide it, and the class is read from them as the peer
//! bus reads it back.

use marspot_peer::control::{AgentKind, ErrorCode, Reject};
use marspot_peer::envelope::Mode;

use crate::plugins::peerbus::argv_class;

#[path = "allow.rs"]
pub(crate) mod allow;

/// The highest class a helper of a parent of class `parent` runs in.
pub(in crate::plugins::helpers) fn cap(parent: Option<Mode>) -> Mode {
    parent.unwrap_or(Mode::Prompting)
}

/// An agent's own flags for a class, on the host.
fn class_flags(agent: AgentKind, class: Mode) -> &'static [&'static str] {
    let bypass = class == Mode::Bypass;
    match agent {
        AgentKind::Claude if bypass => &["--permission-mode", "bypassPermissions"],
        AgentKind::Claude => &["--permission-mode", "default"],
        AgentKind::Codex if bypass => &["-a", "never", "-s", "danger-full-access"],
        AgentKind::Codex => &["-a", "on-request", "-s", "workspace-write"],
        AgentKind::Gemini if bypass => &["--approval-mode", "yolo"],
        AgentKind::Gemini => &["--approval-mode", "default"],
        // kimi's `--yolo` still asks before a risky command; `--auto` never asks
        AgentKind::Kimi if bypass => &["--auto"],
        AgentKind::Kimi => &[],
    }
}

/// The mode a helper is started in, its permission flags on the host
/// (none in a container, `contained`) and its class.
pub(in crate::plugins::helpers) fn resolve(agent: AgentKind, mode: String, parent: Option<Mode>, contained: bool) -> Result<(String, Vec<String>, Option<Mode>), Reject> {
    if contained {
        let (mode, class) = self::contained(agent, &mode, parent)?;
        return Ok((mode, Vec::new(), class));
    }
    let (own, class) = own_flags(agent, &mode, parent)?;
    Ok((mode, own, class))
}

/// The permission flags of `mode` for `agent` on the host under a parent
/// of class `parent`, and the class they run it in.  Refused when that
/// would be above the parent's class, or when a flag given is not known
/// to keep it at or below (see [`allow`]).
pub(in crate::plugins::helpers) fn own_flags(agent: AgentKind, mode: &str, parent: Option<Mode>) -> Result<(Vec<String>, Option<Mode>), Reject> {
    let cap = cap(parent);
    let owned = |f: &[&str]| f.iter().map(|w| (*w).to_string()).collect::<Vec<_>>();
    let words = match mode {
        "auto" => owned(class_flags(agent, cap)),
        "ask" => owned(class_flags(agent, Mode::Prompting)),
        custom => {
            let words = given(custom)?;
            allow::check(agent, &words, parent, false)?;
            complete(agent, words, cap)
        }
    };
    if agent == AgentKind::Codex {
        let (approval, sandbox) = argv_class::codex_said(&argv("codex", &words));
        allow::codex_matched(approval.as_deref(), sandbox.as_deref())?;
    }
    let class = class_of(agent, &words);
    if cap != Mode::Bypass && class != Some(Mode::Prompting) {
        return Err(allow::raise(agent, &format!("mode {mode:?}"), parent));
    }
    Ok((words, class))
}

/// The words of flags given as the mode.
fn given(custom: &str) -> Result<Vec<String>, Reject> {
    let words: Vec<String> = custom.split_whitespace().map(String::from).collect();
    if words.iter().any(|a| a.contains(['\'', '\n', '\r'])) {
        return Err(Reject::new(ErrorCode::BadRequest, "a mode flag holds a quote or a line break"));
    }
    Ok(words)
}

/// Flags given as the mode, with what they leave unsaid about permission
/// filled in with the flags of class `cap`.  codex without approvals
/// runs only with no sandbox: a sandbox given keeps its approvals on.
fn complete(agent: AgentKind, mut words: Vec<String>, cap: Mode) -> Vec<String> {
    let has = |w: &[String], f: &dyn Fn(&str) -> bool| w.iter().any(|x| f(x));
    let fill: Vec<&str> = match agent {
        AgentKind::Claude => {
            let said = |w: &str| w == "--permission-mode" || w.starts_with("--permission-mode=") || w.contains("dangerously-skip-permissions");
            if has(&words, &said) { Vec::new() } else { class_flags(agent, cap).to_vec() }
        }
        AgentKind::Codex => {
            let (approval, sandbox) = argv_class::codex_said(&argv("codex", &words));
            let f = class_flags(agent, cap);
            let mut out = Vec::new();
            if approval.is_none() {
                let boxed = sandbox.as_deref().is_some_and(|s| s != allow::FULL);
                out.extend(if boxed { &["-a", "on-request"][..] } else { &f[..2] });
            }
            if sandbox.is_none() {
                out.extend(&f[2..]);
            }
            out
        }
        AgentKind::Gemini => {
            let said = |w: &str| matches!(w, "-y" | "--yolo" | "--approval-mode") || w.starts_with("--approval-mode=");
            if has(&words, &said) { Vec::new() } else { class_flags(agent, cap).to_vec() }
        }
        AgentKind::Kimi => {
            let said = |w: &str| matches!(w, "--auto" | "--yolo" | "-y" | "--yes");
            if has(&words, &said) { Vec::new() } else { class_flags(agent, cap).to_vec() }
        }
    };
    words.extend(fill.iter().map(|w| (*w).to_string()));
    words
}

/// The class `words` start `agent` in on the host.
pub(in crate::plugins::helpers) fn class_of(agent: AgentKind, words: &[String]) -> Option<Mode> {
    match agent {
        AgentKind::Claude => Some(if claude_bypass(words) { Mode::Bypass } else { Mode::Prompting }),
        AgentKind::Codex => argv_class::codex(&argv("codex", words)),
        AgentKind::Gemini => Some(argv_class::gemini(&argv("gemini", words))),
        AgentKind::Kimi => Some(if words.iter().any(|w| w == "--auto") { Mode::Bypass } else { Mode::Prompting }),
    }
}

/// Whether claude flags run it, or let it be switched, without asking.
fn claude_bypass(words: &[String]) -> bool {
    words.iter().any(|w| w.contains("dangerously-skip-permissions") || w == "--permission-mode=bypassPermissions")
        || words.windows(2).any(|w| w[0] == "--permission-mode" && w[1] == "bypassPermissions")
}

fn argv(program: &str, words: &[String]) -> Vec<String> {
    std::iter::once(program.to_string()).chain(words.iter().cloned()).collect()
}

/// The mode a helper in a container is started in, under a parent of
/// class `parent`, and its class: the container is its sandbox, so codex
/// there always has full access and only its approvals tell the class,
/// `never` the bypass class and any that asks the prompting one.
pub(in crate::plugins::helpers) fn contained(agent: AgentKind, mode: &str, parent: Option<Mode>) -> Result<(String, Option<Mode>), Reject> {
    let cap = cap(parent);
    let (mode, class) = match mode {
        "auto" if cap == Mode::Bypass => ("auto".to_string(), Some(Mode::Bypass)),
        "auto" | "ask" => ("ask".to_string(), Some(Mode::Prompting)),
        custom => {
            let mut words = given(custom)?;
            allow::check(agent, &words, parent, true)?;
            let class = if agent == AgentKind::Codex {
                let (approval, _) = argv_class::codex_said(&argv("codex", &words));
                let approval = approval.unwrap_or_else(|| {
                    let a = if cap == Mode::Bypass { "never" } else { "on-request" };
                    words.extend(["-a".to_string(), a.to_string()]);
                    a.to_string()
                });
                Some(if approval == "never" { Mode::Bypass } else { Mode::Prompting })
            } else {
                words = complete(agent, words, cap);
                class_of(agent, &words)
            };
            (words.join(" "), class)
        }
    };
    if cap != Mode::Bypass && class != Some(Mode::Prompting) {
        return Err(allow::raise(agent, &format!("mode {mode:?}"), parent));
    }
    Ok((mode, class))
}

/// Whether questions of a helper of class `class` go by the result file
/// to its parent of class `parent`: Claude Code asks its user before it
/// takes a message from a session of another class, or of one not known.
pub(in crate::plugins::helpers) fn by_result(caller: &str, class: Option<Mode>, parent: Option<Mode>) -> bool {
    caller == "claude" && (class.is_none() || class != parent)
}

#[cfg(test)]
#[path = "tests_modes.rs"]
mod tests;
