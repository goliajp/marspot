//! The one short name of a model, for every place a person reads it:
//! sidebar rows, helper titles, the title strip's badge.
//!
//! The family keeps its word (`opus`, `gpt`, `gem`), its version is
//! joined with dots (`opus5.5`, `gem2.5`), and each word after the
//! version is cut to its first letter (`gpt5.5c` for codex, `gem2.5fl`
//! for flash-lite).  Release-stage words (`preview`, `exp`, `latest`)
//! and build numbers after them are dropped, so a preview reads like
//! its stable model (`gem3f`).  The agent's name appears only when there
//! is no model to name.

use super::AgentKind;

/// The longest a label gets, in characters, the ellipsis included.
pub const SHORT_LABEL_MAX: usize = 9;

const CLAUDE_FAMILIES: [&str; 4] = ["opus", "sonnet", "haiku", "fable"];

const RELEASE_STAGES: [&str; 4] = ["preview", "exp", "experimental", "latest"];

/// `model_id` is what is known of the model: an id
/// (`claude-opus-5-5-20261001`, `gpt-5.5-codex`, `models/gemini-2.5-pro`),
/// a display name (`Opus 5.5`), an alias (`opus`) or `default`.  The
/// caller passes the model the agent actually runs when it knows it, an
/// alias only when that is all there is.
pub fn short_label(agent: AgentKind, model_id: &str) -> String {
    let cleaned = clean(model_id);
    if cleaned.is_empty() || cleaned == "default" {
        return agent.as_str().to_string();
    }
    let words: Vec<&str> =
        cleaned.split(['-', '_']).filter(|w| !w.is_empty() && !RELEASE_STAGES.contains(w)).collect();
    let label = named(&words).unwrap_or(cleaned);
    capped(label)
}

/// Lowercase, without remarks, provider prefixes or a snapshot date.
fn clean(raw: &str) -> String {
    let mut s = raw.trim();
    for stop in ['(', '['] {
        if let Some(i) = s.find(stop) {
            s = s[..i].trim_end();
        }
    }
    let mut s = s.to_ascii_lowercase().replace(' ', "-");
    for prefix in ["models/", "claude-"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.to_string();
        }
    }
    if let Some(i) = s.rfind('-')
        && s.len() - i == 9
        && s[i + 1..].bytes().all(|b| b.is_ascii_digit())
    {
        s.truncate(i);
    }
    s
}

/// The label of a model this knows the shape of, None for any other.
fn named(words: &[&str]) -> Option<String> {
    let (head, rest) = words.split_first()?;
    if CLAUDE_FAMILIES.contains(head) || *head == "gpt" {
        return Some(family(head, rest));
    }
    if *head == "gemini" {
        return Some(family("gem", rest));
    }
    if *head == "kimi" {
        return match rest {
            ["for", "coding", more @ ..] => Some(family("kimi", more)),
            [] => Some("kimi".to_string()),
            [k, more @ ..] if versioned_word(k, 'k') => Some(family(k, more)),
            _ => None,
        };
    }
    if versioned_word(head, 'o') || versioned_word(head, 'k') {
        return Some(family(head, rest));
    }
    None
}

/// `head`, then the version words joined with dots, then the first
/// letter of each word after them.  Words of four or more digits are
/// dates (`0905`), not versions, and are dropped; so is any number
/// after the first variant word, a build (`pro-002`) or a date part.
fn family(head: &str, rest: &[&str]) -> String {
    let mut out = head.to_string();
    let mut i = 0;
    while i < rest.len() && is_version(rest[i]) {
        if i > 0 {
            out.push('.');
        }
        out.push_str(rest[i]);
        i += 1;
    }
    for w in &rest[i..] {
        if w.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        out.push(initial(w));
    }
    out
}

fn is_version(w: &str) -> bool {
    let digits = w.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    let short = !w.contains('.') && w.len() >= 4;
    w.starts_with(|c: char| c.is_ascii_digit()) && !(digits && short)
}

/// `o3`, `o4`, `k2`, `k2.5`: a letter and a version in one word.
fn versioned_word(w: &str, letter: char) -> bool {
    let Some(v) = w.strip_prefix(letter) else { return false };
    !v.is_empty() && v.starts_with(|c: char| c.is_ascii_digit()) && v.bytes().all(|b| b.is_ascii_digit() || b == b'.')
}

/// `max` would read as `m`, which `mini` already is.
fn initial(w: &str) -> char {
    match w {
        "max" => 'x',
        _ => w.chars().next().unwrap_or('-'),
    }
}

fn capped(label: String) -> String {
    if label.chars().count() <= SHORT_LABEL_MAX {
        return label;
    }
    let mut out: String = label.chars().take(SHORT_LABEL_MAX - 1).collect();
    out.push('\u{2026}');
    out
}
