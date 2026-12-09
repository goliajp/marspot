//! What is kept of a helper that ended: `helpers/<id>/run.json` beside
//! its task and result, written when it ends, so a host that comes back
//! can find a run by its tag and read its result.  Kept as long as the
//! directory is (`helper_dirs`): 7 days after the end, and only the
//! newest 256 runs.

use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use marspot_json::{Value, obj};

use crate::helper_types::{EndWhy, HelperId, HelperInfo, HelperState, Parent};
use crate::meta::Meta;
use crate::root::Root;
use crate::types::{Agent, SessionId};

const FILE: &str = "run.json";

fn why_str(w: &EndWhy) -> String {
    match w {
        EndWhy::Done => "done".into(),
        EndWhy::Stopped => "stopped".into(),
        EndWhy::StopAt { reading } => format!("stop-at:{reading}"),
        EndWhy::ParentEnded => "parent-ended".into(),
        EndWhy::Idle => "idle".into(),
        EndWhy::AgentExited { code: Some(c) } => format!("agent-exited:{c}"),
        EndWhy::AgentExited { code: None } => "agent-exited".into(),
        EndWhy::Budget => "budget".into(),
        EndWhy::Lost => "lost".into(),
        EndWhy::Unread { ids } => format!("unread:{}", ids.join(",")),
    }
}

fn why_of(s: &str) -> Option<EndWhy> {
    Some(match s.split_once(':') {
        Some(("stop-at", n)) => EndWhy::StopAt { reading: n.parse().ok()? },
        Some(("agent-exited", c)) => EndWhy::AgentExited { code: Some(c.parse().ok()?) },
        Some(("unread", ids)) => EndWhy::Unread { ids: ids.split(',').filter(|i| !i.is_empty()).map(str::to_string).collect() },
        Some(_) => return None,
        None => match s {
            "done" => EndWhy::Done,
            "stopped" => EndWhy::Stopped,
            "parent-ended" => EndWhy::ParentEnded,
            "idle" => EndWhy::Idle,
            "agent-exited" => EndWhy::AgentExited { code: None },
            "budget" => EndWhy::Budget,
            "lost" => EndWhy::Lost,
            _ => return None,
        },
    })
}

/// Write what `meta`'s helper was and why it ended into its directory.
pub(crate) fn write(root: &Root, meta: &Meta, why: &EndWhy) {
    let dir = root.helper_dir(meta.id.0);
    let Some(h) = &meta.helper else { return };
    if !dir.is_dir() {
        return;
    }
    let mut v = obj([
        ("id", Value::from(meta.id.0 as i64)),
        ("parent", Value::from(match h.parent {
            Parent::Host => 0,
            Parent::Session(s) => s.0 as i64,
        })),
        ("agent", Value::from(if meta.agent == Agent::Claude { "claude" } else { "codex" })),
        ("startedAt", Value::from(meta.started_at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64)),
        ("why", Value::from(why_str(why))),
    ]);
    if let Some(m) = &meta.model {
        v.set("model", Value::from(m.as_str()));
    }
    if let Some(p) = meta.profile {
        v.set("account", Value::from(i64::from(p)));
    }
    if let Some(t) = &h.tag {
        v.set("tag", Value::from(t.as_str()));
    }
    let tmp = dir.join("run.json.tmp");
    if std::fs::write(&tmp, v.to_json()).is_ok() {
        let _ = std::fs::rename(&tmp, dir.join(FILE));
    }
}

/// `result.md` of helper directory `dir`, when it holds anything.
pub(crate) fn result_path(dir: &Path) -> Option<std::path::PathBuf> {
    let p = dir.join("result.md");
    std::fs::metadata(&p).is_ok_and(|m| m.len() > 0).then_some(p)
}

fn read(dir: &Path) -> Option<HelperInfo> {
    let v = marspot_json::parse(&std::fs::read_to_string(dir.join(FILE)).ok()?).ok()?;
    let num = |k: &str| v.get(k).and_then(Value::i64).and_then(|n| u64::try_from(n).ok());
    let parent = num("parent")?;
    Some(HelperInfo {
        id: HelperId(num("id")?),
        parent: if parent == 0 { Parent::Host } else { Parent::Session(SessionId(parent)) },
        agent: if v.str_at("agent")? == "claude" { Agent::Claude } else { Agent::Codex },
        model: v.str_at("model").map(str::to_string),
        account: num("account").and_then(|p| u8::try_from(p).ok()),
        state: HelperState::Ended,
        started_at: UNIX_EPOCH + Duration::from_secs(num("startedAt")?),
        first_line: None,
        tag: v.str_at("tag").map(str::to_string),
        ended: Some(why_of(v.str_at("why")?)?),
        result: result_path(dir),
    })
}

/// Every run kept on disk.
pub(crate) fn all(root: &Root) -> Vec<HelperInfo> {
    let Ok(rd) = std::fs::read_dir(root.path().join("helpers")) else { return Vec::new() };
    rd.flatten().filter_map(|e| read(&e.path())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_end_reads_back_as_written() {
        for w in [
            EndWhy::Done,
            EndWhy::Stopped,
            EndWhy::StopAt { reading: 80 },
            EndWhy::ParentEnded,
            EndWhy::Idle,
            EndWhy::AgentExited { code: Some(-1) },
            EndWhy::AgentExited { code: None },
            EndWhy::Budget,
            EndWhy::Lost,
            EndWhy::Unread { ids: vec!["0a658b9d-9b3d-4895-9b72-bd05f83c427a".into(), "d3f7ede4-f1cc-4c46-a4ee-a6b9a86e7dca".into()] },
            EndWhy::Unread { ids: Vec::new() },
        ] {
            assert_eq!(why_of(&why_str(&w)), Some(w));
        }
        assert_eq!(why_of("later"), None);
    }
}
