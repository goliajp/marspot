//! Helpers that stopped, kept by the conversation they were in, so a
//! later helper can go on with one of them by its name: derived from
//! the log like the rest of the table, at most [`CAP`] of them.

use std::collections::BTreeMap;

use marspot_peer::control::AgentKind;

use super::table::Helper;

/// Stopped helpers kept at most; past it the one that stopped first goes.
pub(super) const CAP: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Past {
    pub agent: AgentKind,
    pub cwd: String,
    /// Its pane's full name when it started.
    pub pane: String,
    /// The name it was given (`name`), or empty.
    pub label: String,
    pub conv: String,
    /// The account it ran on last.
    pub account: String,
    /// When it stopped (ms after the epoch).
    pub last_ms: u64,
}

impl Past {
    /// What `h`, stopping at `at_ms`, leaves; None when its conversation
    /// or directory is not known.
    pub fn of_helper(h: &Helper, at_ms: u64) -> Option<Past> {
        Some(Past {
            agent: h.started.agent,
            cwd: h.started.cwd.clone()?,
            pane: h.started.pane.clone(),
            label: h.started.label.clone(),
            conv: h.own_conv.clone()?,
            account: h.account.clone(),
            last_ms: at_ms,
        })
    }

    /// Whether `name` is its pane's name, the name it was given, or its
    /// conversation id.
    pub fn named(&self, name: &str) -> bool {
        !name.is_empty() && (self.pane == name || self.label == name || self.conv == name)
    }

    pub fn kv(&self) -> Vec<(&'static str, String)> {
        vec![
            ("agent", self.agent.as_str().into()),
            ("cwd", self.cwd.clone()),
            ("pane", self.pane.clone()),
            ("label", self.label.clone()),
            ("conv", self.conv.clone()),
            ("account", self.account.clone()),
            ("last_ms", self.last_ms.to_string()),
        ]
    }

    pub fn of(get: &dyn Fn(&str) -> Option<String>) -> Option<Past> {
        Some(Past {
            agent: AgentKind::parse(&get("agent")?)?,
            cwd: get("cwd")?,
            pane: get("pane").unwrap_or_default(),
            label: get("label").unwrap_or_default(),
            conv: get("conv")?,
            account: get("account").unwrap_or_default(),
            last_ms: get("last_ms")?.parse().ok()?,
        })
    }
}

/// Keep `p` under `sid`: one entry a conversation, the oldest out past
/// [`CAP`].
pub(super) fn keep(past: &mut BTreeMap<u64, Past>, sid: u64, p: Past) {
    past.retain(|_, q| q.conv != p.conv);
    if past.len() >= CAP && !past.contains_key(&sid) {
        let first = past.iter().min_by_key(|(_, q)| q.last_ms).map(|(k, q)| (*k, q.last_ms));
        match first {
            // older than all it would join: it is the one out
            Some((_, oldest)) if p.last_ms < oldest => return,
            Some((k, _)) => {
                past.remove(&k);
            }
            None => {}
        }
    }
    past.insert(sid, p);
}
