//! Which conversation a resumed helper goes on with.  A helper's own
//! conversation is written down while it runs (`Event::OwnConv`) and
//! kept once it stops (`past`), so a new helper can name the helper it
//! follows, or the conversation itself; with several helpers of one
//! agent in a directory, "the last one" is not guessed.

use marspot_peer::control::request::helper::is_conversation_id;
use marspot_peer::control::{AgentKind, ErrorCode, HelperStartArgs, Reject};

use super::Shared;
use super::table::{Event, Table};
use crate::plugins::handoff::launch_line::Resume;

/// What the call asked for.
pub(super) use marspot_peer::control::Resume as Asked;

impl Shared {
    /// Write down the conversation helper `sid` is in, as its agent's
    /// record names it, when that is new.  Read while its agent runs: at
    /// each stop that is told, and before its pane is closed.
    pub(super) fn note_own_conv(&self, sid: u64) {
        let Some(c) = crate::plugins::peerbus::conversation_of(sid) else { return };
        if self.table().map.get(&sid).is_some_and(|h| h.own_conv.as_deref() != Some(c.id.as_str())) {
            self.record(sid, Event::OwnConv(c.id));
        }
    }
}

/// What a resume comes to.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Choice {
    /// The newest conversation in the directory, as the agent finds it:
    /// no helper of that agent worked there.
    Newest,
    /// This conversation; `cwd` and `account` where the helper that was
    /// in it worked, when one was.
    Conv { id: String, cwd: Option<String>, account: Option<String>, from: Option<String> },
}

/// A helper a resume may mean.
#[derive(Clone, Debug, PartialEq)]
struct Candidate {
    name: String,
    conv: String,
    cwd: String,
    account: String,
    /// When it stopped (ms after the epoch); None: it runs.
    stopped_ms: Option<u64>,
}

impl Candidate {
    fn line(&self) -> String {
        let when = match self.stopped_ms {
            None => "still running".to_string(),
            Some(ms) => {
                let (mo, d, h, mi) = marspot::cc_usage::local_mdhm((ms / 1000) as i64);
                format!("last active {mo:02}-{d:02} {h:02}:{mi:02}")
            }
        };
        format!("{} (conversation {}, {when})", self.name, self.conv)
    }
}

/// The helpers of `agent` whose conversation is known, running or
/// stopped, newest first.
fn candidates(t: &Table, agent: AgentKind) -> Vec<Candidate> {
    let name = |pane: &str, label: &str| if label.is_empty() || label == pane { pane.to_string() } else { format!("{pane} \"{label}\"") };
    let live = t.map.values().filter(|h| h.started.agent == agent).filter_map(|h| {
        Some(Candidate {
            name: name(&h.started.pane, &h.started.label),
            conv: h.own_conv.clone()?,
            cwd: h.started.cwd.clone()?,
            account: h.account.clone(),
            stopped_ms: None,
        })
    });
    let past = t.past.values().filter(|p| p.agent == agent).map(|p| Candidate {
        name: name(&p.pane, &p.label),
        conv: p.conv.clone(),
        cwd: p.cwd.clone(),
        account: p.account.clone(),
        stopped_ms: Some(p.last_ms),
    });
    let mut all: Vec<Candidate> = live.chain(past).collect();
    all.sort_by_key(|c| std::cmp::Reverse(c.stopped_ms.unwrap_or(u64::MAX)));
    all
}

fn named(t: &Table, agent: AgentKind, name: &str) -> Vec<Candidate> {
    let live = t.map.values().filter(|h| h.started.agent == agent && h.own_conv.is_some());
    let live: Vec<&str> = live.filter(|h| h.started.pane == name || h.started.label == name || h.own_conv.as_deref() == Some(name)).filter_map(|h| h.own_conv.as_deref()).collect();
    let past: Vec<&str> = t.past.values().filter(|p| p.agent == agent && p.named(name)).map(|p| p.conv.as_str()).collect();
    candidates(t, agent).into_iter().filter(|c| live.contains(&c.conv.as_str()) || past.contains(&c.conv.as_str())).collect()
}

/// `name` is neither a helper's nor a conversation id of `agent`.
fn unknown(t: &Table, agent: AgentKind, name: &str) -> Reject {
    let a = agent.as_str();
    let known = candidates(t, agent);
    if known.is_empty() {
        return Reject::new(ErrorCode::BadRequest, format!("no {a} helper named {name}, and it is not a {a} conversation id; no {a} helper's conversation is known"));
    }
    refuse(format!("no {a} helper named {name}, and it is not a {a} conversation id; the known ones"), &known)
}

fn refuse(lead: String, found: &[Candidate]) -> Reject {
    let list: Vec<String> = found.iter().map(Candidate::line).collect();
    Reject::new(ErrorCode::BadRequest, format!("{lead}: {}", list.join("; ")))
}

/// The one candidate `found` holds, unless it runs.
fn one(c: Candidate) -> Result<Choice, Reject> {
    if c.stopped_ms.is_none() {
        let why = format!("{} is still running in that conversation: send it the work, or stop it and resume it then", c.name);
        return Err(Reject::new(ErrorCode::BadRequest, why));
    }
    Ok(Choice::Conv { id: c.conv, cwd: Some(c.cwd), account: Some(c.account), from: Some(c.name) })
}

/// Where `choice` puts the helper `a` asked for in `cwd`: in the
/// directory and on the account of the helper it follows, unless the
/// call named its own; the call as it then is, when that changed it.
pub(super) fn placed(a: &HelperStartArgs, cwd: String, choice: Option<&Choice>) -> (String, Option<HelperStartArgs>) {
    let Some(Choice::Conv { cwd: was, account, .. }) = choice else { return (cwd, None) };
    let cwd = if a.cwd.is_none() { was.clone().unwrap_or(cwd) } else { cwd };
    let n = account.as_deref().and_then(|l| l.strip_prefix('P')).and_then(|n| n.parse::<u8>().ok());
    (cwd, (a.profile.is_none() && n.is_some()).then(|| HelperStartArgs { profile: n, ..a.clone() }))
}

/// How its script starts `agent` for `choice` (none: on a new
/// conversation), with a note when that is not what was asked;
/// `has_last`: whether `cwd` holds a conversation to go on with, None
/// when this build cannot tell.
pub(super) fn launch_of<'a>(choice: Option<&'a Choice>, agent: AgentKind, cwd: &str, has_last: impl FnOnce() -> Option<bool>) -> (Resume<'a>, Option<String>) {
    match choice {
        None => (Resume::New, None),
        Some(Choice::Conv { id, .. }) => (Resume::Id(id), None),
        Some(Choice::Newest) => match has_last() {
            Some(false) => (Resume::New, Some(format!("no {} conversation in {cwd} to go on with; this is a new one", agent.as_str()))),
            _ => (Resume::Last, None),
        },
    }
}

/// The model of conversation `id` for a call `a` that names none, as
/// the account under `home` recorded it.
pub(super) fn model_of_conv(a: &HelperStartArgs, home: &std::path::Path, resume: Resume) -> Option<HelperStartArgs> {
    let Resume::Id(_) = resume else { return None };
    let model = a.model.is_none().then(|| crate::plugins::handoff::launch_line::model_for(super::launch::agent_of(a.agent), home, resume, None)).flatten()?;
    Some(HelperStartArgs { model: Some(model), ..a.clone() })
}

/// What a resume of `agent` asked as `want`, in `cwd` (where the new
/// helper works when no helper is named), comes to in table `t`.
pub(super) fn choose(t: &Table, agent: AgentKind, cwd: &str, want: &Asked) -> Result<Choice, Reject> {
    let a = agent.as_str();
    match want {
        Asked::Last => {
            let mut here: Vec<Candidate> = candidates(t, agent).into_iter().filter(|c| c.cwd == cwd).collect();
            match here.len() {
                0 => Ok(Choice::Newest),
                1 => one(here.remove(0)),
                n => Err(refuse(format!("{n} {a} helpers worked in {cwd}; give `resume` one of their names or conversation ids"), &here)),
            }
        }
        Asked::From(name) => {
            let mut found = named(t, agent, name);
            match found.len() {
                1 => one(found.remove(0)),
                // no helper's: taken as it is only when shaped as the agent's ids
                0 if is_conversation_id(agent, name) => Ok(Choice::Conv { id: name.clone(), cwd: None, account: None, from: None }),
                0 => Err(unknown(t, agent, name)),
                n => Err(refuse(format!("{n} {a} helpers are named {name}; give `resume` the conversation id of one"), &found)),
            }
        }
    }
}

/// The conversation `choice` goes on with when a helper was seen in it:
/// the one the new helper is written down as in from its start.  Any
/// other is read off the agent's own record once it runs.
pub(super) fn seen_conv(choice: Option<&Choice>) -> Option<&str> {
    match choice {
        Some(Choice::Conv { id, from: Some(_), .. }) => Some(id),
        _ => None,
    }
}
