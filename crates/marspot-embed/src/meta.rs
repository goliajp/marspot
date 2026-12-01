//! What the host records of each session it started, so that a host
//! that comes back, or a machine that restarted, finds the session and
//! starts its agent again the same way.  Written before `start` returns.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use marspot_json::{Value, obj};

use crate::root::Root;
use crate::helper_types::Parent;
use crate::types::{Agent, Class, SessionId, SessionName};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Meta {
    pub id: SessionId,
    pub name: SessionName,
    pub agent: Agent,
    pub model: Option<String>,
    pub profile: Option<u8>,
    /// the agent's configuration directory the lease gave
    pub config_dir: PathBuf,
    pub cwd: PathBuf,
    pub args: Vec<String>,
    pub class: Class,
    pub resident: bool,
    /// the conversation id the agent was started with
    pub conversation: String,
    pub started_at: SystemTime,
    /// set for a helper
    pub helper: Option<HelperMeta>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HelperMeta {
    pub parent: Parent,
    pub tag: Option<String>,
    /// ended this long after `started_at`
    pub budget: Option<Duration>,
}

fn class_str(c: Class) -> &'static str {
    match c {
        Class::Bypass => "bypass",
        Class::Prompting => "prompting",
    }
}

impl Meta {
    pub(crate) fn to_json(&self) -> String {
        let secs = self.started_at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
        let mut v = obj([
            ("version", Value::from(1i64)),
            ("id", Value::from(self.id.0 as i64)),
            ("name", Value::from(self.name.as_str())),
            ("agent", Value::from(if self.agent == Agent::Claude { "claude" } else { "codex" })),
            ("configDir", Value::from(self.config_dir.to_string_lossy().as_ref())),
            ("cwd", Value::from(self.cwd.to_string_lossy().as_ref())),
            ("args", Value::Arr(self.args.iter().map(|a| Value::from(a.as_str())).collect())),
            ("class", Value::from(class_str(self.class))),
            ("resident", Value::from(self.resident)),
            ("conversation", Value::from(self.conversation.as_str())),
            ("startedAt", Value::from(secs)),
        ]);
        if let Some(m) = &self.model {
            v.set("model", Value::from(m.as_str()));
        }
        if let Some(p) = self.profile {
            v.set("profile", Value::from(i64::from(p)));
        }
        if let Some(h) = &self.helper {
            let parent = match h.parent {
                Parent::Host => 0,
                Parent::Session(s) => s.0 as i64,
            };
            v.set("helperParent", Value::from(parent));
            if let Some(tag) = &h.tag {
                v.set("helperTag", Value::from(tag.as_str()));
            }
            if let Some(b) = h.budget {
                v.set("helperBudgetMs", Value::from(b.as_millis() as i64));
            }
        }
        v.to_json()
    }

    /// `None` for a record this build cannot read whole.
    pub(crate) fn parse(text: &str) -> Option<Meta> {
        let v = marspot_json::parse(text).ok()?;
        let s = |k: &str| v.str_at(k).map(str::to_string);
        Some(Meta {
            id: SessionId(u64::try_from(v.get("id")?.i64()?).ok()?),
            name: SessionName::new(v.str_at("name")?).ok()?,
            agent: match v.str_at("agent")? {
                "claude" => Agent::Claude,
                "codex" => Agent::Codex,
                _ => return None,
            },
            model: s("model"),
            profile: v.get("profile").and_then(Value::i64).and_then(|p| u8::try_from(p).ok()),
            config_dir: PathBuf::from(v.str_at("configDir")?),
            cwd: PathBuf::from(v.str_at("cwd")?),
            args: v.get("args")?.arr().iter().filter_map(|a| a.str().map(str::to_string)).collect(),
            class: match v.str_at("class")? {
                "bypass" => Class::Bypass,
                "prompting" => Class::Prompting,
                _ => return None,
            },
            resident: v.get("resident")?.bool()?,
            conversation: s("conversation")?,
            started_at: UNIX_EPOCH + Duration::from_secs(u64::try_from(v.get("startedAt")?.i64()?).ok()?),
            helper: v.get("helperParent").and_then(Value::i64).and_then(|p| u64::try_from(p).ok()).map(|p| HelperMeta {
                parent: if p == 0 { Parent::Host } else { Parent::Session(SessionId(p)) },
                tag: s("helperTag"),
                budget: v.get("helperBudgetMs").and_then(Value::i64).and_then(|b| u64::try_from(b).ok()).map(Duration::from_millis),
            }),
        })
    }

    pub(crate) fn write(&self, root: &Root) -> std::io::Result<()> {
        let path = root.record(self.id.0);
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, self.to_json())?;
        std::fs::rename(&tmp, path)
    }
}

/// Every record of the root that reads, in session order.
pub(crate) fn all(root: &Root) -> Vec<Meta> {
    let Ok(rd) = std::fs::read_dir(root.records_dir()) else { return Vec::new() };
    let mut out: Vec<Meta> = rd
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".json"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| Meta::parse(&t))
        .collect();
    out.sort_by_key(|m| m.id);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_reads_back_as_written() {
        let m = Meta {
            id: SessionId(7),
            name: SessionName::new("w1").unwrap(),
            agent: Agent::Claude,
            model: Some("m1".into()),
            profile: Some(3),
            config_dir: "/tmp/c".into(),
            cwd: "/tmp/w".into(),
            args: vec!["--add-dir".into(), "/tmp/a \"b\"".into()],
            class: Class::Prompting,
            resident: true,
            conversation: "u-1".into(),
            started_at: UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            helper: Some(HelperMeta { parent: Parent::Session(SessionId(2)), tag: Some("t".into()), budget: Some(Duration::from_secs(90)) }),
        };
        assert_eq!(Meta::parse(&m.to_json()), Some(m));
    }
}
