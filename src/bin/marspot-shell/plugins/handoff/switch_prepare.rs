//! Prepare a handoff from the source's history and confirm its identity.

use std::path::{Path, PathBuf};

use super::Leaving;
use super::super::ledger::{self, Ledger, Side};
use super::super::note::switch_note;
use super::super::transcript::{self, Agent};
use super::super::{claude, codex as codex_history, gemini as gemini_history, history, kimi as kimi_history};
use crate::plugins::{codex, gemini, kimi, peerbus};

/// Where the leaving agent's history is.  May read file tails, so it
/// runs on the job thread, not in a hook.
pub(super) fn history_of(l: &Leaving) -> Option<PathBuf> {
    match l.agent {
        Agent::Claude => history::claude_transcript(&l.home, l.session_id.as_deref()?),
        Agent::Codex => match l.session_id.as_deref() {
            Some(id) => history::codex_rollout(&l.home, id),
            None => codex::newest_rollout_for_cwd(&l.home, l.cwd.as_deref()?),
        },
        Agent::Gemini => gemini::session_by_id(&gemini::config_dir(&l.home), l.cwd.as_deref()?, l.session_id.as_deref()?),
        Agent::Kimi => kimi::wire_of(&l.home, l.session_id.as_deref()?),
    }
}

/// Everything the job thread decides, in one place so it can be
/// tested without a pane.
pub(super) struct Outcome {
    pub(super) message: Option<String>,
    pub(super) next: Ledger,
    pub(super) source_id: Option<String>,
}

pub(super) fn prepare(sid: u64, dir: &Path, leaving: &Leaving, to: Agent, resume: Option<&str>, ledger: &Ledger)
    -> Result<Outcome, String>
{
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let obs = crate::observe::shared().latest();
    let live: Vec<u64> = obs.sessions.iter().map(|s| s.entry.id).chain(std::iter::once(sid)).collect();
    ledger::prune(dir, &live);
    if leaving.agent == Agent::Codex && peerbus::identity_conflict(sid, leaving.proc) {
        return Err("the pane no longer has a confirmed Codex conversation".into());
    }
    let history = history_of(leaving);
    let switch = switch_note(leaving);
    prepare_in(sid, dir, leaving, to, resume, ledger, history, &switch)
}

pub(super) fn prepare_in(
    sid: u64,
    dir: &Path,
    leaving: &Leaving,
    to: Agent,
    resume: Option<&str>,
    ledger: &Ledger,
    history_path: Option<PathBuf>,
    switch: &transcript::Switch,
) -> Result<Outcome, String> {
    let mut next = ledger.clone();
    if resume.is_none() {
        // A fresh session is about to start; whatever the pane had
        // with `to` is not coming back.
        next.set(to, None);
    }
    let Some(path) = history_path else {
        // Nothing written yet — an agent that has not taken a turn.
        return Ok(Outcome { message: None, next, source_id: None });
    };
    let io = |e: std::io::Error| format!("{}: {e}", path.display());
    let x = match leaving.agent {
        Agent::Claude => {
            let id = leaving.session_id.clone().unwrap_or_default();
            claude::read(&path, &id, ledger.watermark(Agent::Claude, &id)).map_err(io)?
        }
        Agent::Codex => {
            let id = history::codex_id_of(&path).unwrap_or_default();
            codex_history::read(&path, ledger.watermark(Agent::Codex, &id)).map_err(io)?
        }
        Agent::Gemini => {
            let id = leaving.session_id.clone().unwrap_or_default();
            gemini_history::read(&path, ledger.watermark(Agent::Gemini, &id)).map_err(io)?
        }
        Agent::Kimi => {
            let id = leaving.session_id.clone().unwrap_or_default();
            kimi_history::read(&path, ledger.watermark(Agent::Kimi, &id)).map_err(io)?
        }
    };
    next.set(leaving.agent, Some(Side { id: x.session_id.clone(), offset: x.end_offset }));
    let source_id = Some(x.session_id.clone());
    if x.turns.is_empty() {
        return Ok(Outcome { message: None, next, source_id });
    }
    let continuing = resume.is_some();
    let doc = ledger::doc_path(dir, sid);
    ledger::write_atomic(&doc, transcript::render(&x, continuing, switch).as_bytes())
        .map_err(|e| format!("{}: {e}", doc.display()))?;
    let next_step = if leaving.asked && matches!((leaving.agent, to), (Agent::Claude, Agent::Codex) | (Agent::Codex, Agent::Claude)) {
        transcript::Next::Manual
    } else if leaving.go_on {
        transcript::Next::Quota
    } else {
        transcript::Next::Wait
    };
    Ok(Outcome { message: Some(transcript::message(leaving.agent, &doc, continuing, switch, next_step)), next, source_id })
}

pub(super) fn codex_source_agrees(sid: u64, leaving: &Leaving, read: Option<&str>) -> bool {
    let views = peerbus::threads();
    let bound = views.get(&sid).filter(|view| view.codex == leaving.proc).map(|v| v.thread.as_str());
    let expected = read.or(leaving.session_id.as_deref());
    let title = expected.and_then(|id| peerbus::title_claim(sid, leaving.proc, id));
    !peerbus::identity_conflict(sid, leaving.proc)
        && expected.is_none_or(|id| !peerbus::thread_claimed_elsewhere(sid, id))
        && source_agrees(leaving.session_id.as_deref(), read, bound, title)
}

pub(super) fn source_agrees(started_with: Option<&str>, read: Option<&str>, bound: Option<&str>, title: Option<bool>) -> bool {
    let expected = read.or(started_with);
    title != Some(false)
        && started_with.is_none_or(|id| Some(id) == expected)
        && bound.is_none_or(|id| Some(id) == expected)
        && (read.is_none() || started_with.is_some() || bound.is_some() || title == Some(true))
}
