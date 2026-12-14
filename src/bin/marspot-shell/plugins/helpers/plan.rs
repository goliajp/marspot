//! What a helper's start decides before its pane opens, in two steps:
//! where it runs (its model as far as the call and the parent pane say,
//! directory, conversation, account), then how (the model the account
//! and conversation settle on, mode, effort, role).  A start refused
//! here opens no pane.  Then what its start records and answers.

use marspot_peer::control::{AgentKind, ErrorCode, HelperStartArgs, Isolation, Reject, sha256};
use marspot_peer::envelope::Mode;
use marspot_peer::json::{Value, obj};

use super::started::{Choice, Started};
use super::{Shared, caller_kind, container, launch, model_pick, resume};
use crate::pane_control::helpers_port::Port;
use crate::plugins::handoff::launch_line::Resume;
use crate::plugins::usage::for_helpers::credits::Stop;

#[path = "effort.rs"]
pub(super) mod effort;
#[path = "role.rs"]
pub(super) mod role;
#[path = "others.rs"]
mod others;

/// Where a helper runs.
pub(super) struct Place {
    /// The call as the steps so far filled it in.
    pub a: HelperStartArgs,
    pub parent: u64,
    pub cwd: String,
    pub choice: Option<resume::Choice>,
    pub boxed: Option<container::Ready>,
    pub account: launch::Account,
    pub stop_at: Stop,
    pub past_stop: Option<String>,
    /// The allocation said a plain model costs less: the parent's Fable
    /// or 1M context is not inherited past that.
    plain: bool,
    model_asked: Option<String>,
    model_from: &'static str,
}

pub(super) fn place(s: &Shared, port: &mut Port, a: &HelperStartArgs) -> Result<Place, Reject> {
    // a model filled in below (Fable by default, the parent's) gives
    // way to the ordinary pick where it fits no account; one asked for
    // is never given up
    let (named, model_asked) = (a.model.is_some(), a.model.clone());
    let defaulted = launch::with_default_model(a);
    let mut model_from = if defaulted.is_some() { "allocation" } else if named { "asked" } else { "" };
    let plain = launch::decides_fable(a) && defaulted.is_none();
    let a = defaulted.as_ref().unwrap_or(a);
    let parent = match &a.parent {
        Some(p) => port.target(p)?,
        None => port.caller().ok_or_else(|| Reject::new(ErrorCode::BadRequest, "from outside the panes, name the helper's `parent` pane"))?,
    };
    let early = model_pick::early(a, parent, plain);
    if early.is_some() {
        model_from = "pane";
    }
    let a = early.as_ref().unwrap_or(a);
    let cwd = a.cwd.clone().or_else(|| port.cwd_of(parent)).ok_or_else(|| Reject::new(ErrorCode::BadRequest, "no `cwd`, and the parent pane's is not known"))?;
    let choice = a.resume.as_ref().map(|r| resume::choose(&s.table(), a.agent, &cwd, r)).transpose()?;
    let (cwd, placed) = resume::placed(a, cwd, choice.as_ref());
    let asked_profile = a.profile.is_some();
    let a = placed.as_ref().unwrap_or(a);
    if !std::path::Path::new(&cwd).is_dir() {
        return Err(Reject::new(ErrorCode::BadRequest, format!("{cwd} is not a directory")));
    }
    let boxed = (a.isolation == Isolation::Container).then(|| container::check(a, named, &cwd)).transpose()?;
    let (account, stop_at, past_stop) = match &boxed {
        Some(b) => (b.account.clone(), b.stop_at, None),
        None => launch::pick_account(a.agent, a.profile, a.model.as_deref(), launch::want_of(a, named))?,
    };
    if asked_profile {
        launch::note_asked(a.agent, account.n, a.model.as_deref());
    }
    Ok(Place { a: a.clone(), parent, cwd, choice, boxed, account, stop_at, past_stop, plain, model_asked, model_from })
}

/// How a helper runs.
pub(super) struct Shape {
    /// The call with the model it starts on.
    pub a: HelperStartArgs,
    pub parent_name: String,
    pub caller: &'static str,
    pub parent_class: Option<Mode>,
    pub mode: String,
    /// The flags of its mode, and `--effort` for claude.
    pub own: Vec<String>,
    pub class: Option<Mode>,
    pub host_codex: bool,
    /// A host codex's effort, set on its thread before the task goes in;
    /// None: left to its config.
    pub codex_effort: Option<String>,
    pub choice: Choice,
    pub role: Option<role::Prepared>,
}

pub(super) fn shape(p: &Place, port: &mut Port, resume: Resume) -> Result<Shape, Reject> {
    let late = resume::model_of_conv(&p.a, &p.account.home, resume)
        .map(|a| (a, "conversation"))
        .or_else(|| model_pick::late(&p.a, p.parent, &p.account.home, &p.cwd, resume == Resume::Last, p.plain));
    let model_from = late.as_ref().map_or(p.model_from, |(_, from)| from);
    let a = late.map_or_else(|| p.a.clone(), |(a, _)| a);
    let reading = port.front_of(p.parent).as_ref().map(|f| launch::parent_class::of_front(f, p.parent));
    let parent_class = reading.as_ref().and_then(|r| r.class);
    let how = reading.as_ref().map_or("front=none", |r| r.how.as_str());
    let class_name = parent_class.map_or("-", |m| m.as_str());
    marspot::lx_info!("helpers.parent_class", &format!("parent={} {how} class={class_name}", p.parent));
    let contained = p.boxed.is_some();
    // refused here, before a pane opens, when above the parent's class
    let (mode, mut own, class) = launch::modes::resolve(a.agent, launch::mode_of(a.mode.as_deref()), parent_class, contained)?;
    if a.effort.is_some() {
        effort::supported(a.agent, contained)?;
    }
    if !a.role.is_empty() && (a.agent != AgentKind::Claude || contained) {
        return Err(Reject::new(ErrorCode::BadRequest, "a role (settings, setting_sources, strict_mcp) is for a claude helper on the host"));
    }
    let host_codex = a.agent == AgentKind::Codex && !contained;
    let flagged = host_codex.then(|| launch::modes::allow::take_effort(&mut own)).flatten();
    let codex_effort = if host_codex { effort::codex(a.effort.as_deref(), flagged)? } else { None };
    let claude_effort = (a.agent == AgentKind::Claude && !contained).then(|| effort::claude(a.effort.as_deref(), p.parent)).transpose()?;
    if let Some((e, _)) = &claude_effort {
        own.extend(["--effort".to_string(), e.clone()]);
    }
    // its file is written into the helper's directory once that exists
    let hook = crate::plugins::peerbus::claude_hooks::our_command();
    let role = role::prepare(&a.role, &p.account.home, parent_class, hook.as_deref())?;
    let (effort, effort_from) = claude_effort.or(codex_effort.clone()).map_or((None, ""), |(e, f)| (Some(e), f));
    let choice = Choice {
        model_asked: p.model_asked.clone(),
        model_from: model_from.to_string(),
        effort_asked: a.effort.clone(),
        effort,
        effort_from: effort_from.to_string(),
        role: role::summary(&a.role),
    };
    let codex_effort = codex_effort.map(|(e, _)| e);
    Ok(Shape { parent_name: port.full_name(p.parent), caller: caller_kind::of(port), parent_class, mode, own, class, host_codex, codex_effort, choice, role, a })
}

/// What the start of the helper planned as `p` and `sh` records, its
/// pane named `pane`.
pub(super) fn started(s: &Shared, p: &Place, sh: &Shape, pane: String) -> Started {
    let a = &sh.a;
    Started {
        parent: p.parent,
        caller: sh.caller.to_string(),
        agent: a.agent,
        account: p.account.label(),
        model: a.model.clone().unwrap_or_else(|| "default".into()),
        mode: sh.mode.clone(),
        isolation: a.isolation,
        budget_min: a.budget_minutes,
        task_line: super::service::first_line(&a.task),
        task_sha: sha256::digest(a.task.as_bytes()).iter().map(|b| format!("{b:02x}")).collect(),
        label: a.name.clone().unwrap_or_default(),
        title: a.title.as_deref().map(super::service::first_line).unwrap_or_default(),
        conv: crate::plugins::peerbus::conversation_of(p.parent).map(|c| c.id),
        root: Some(s.root_over(p.parent)),
        stop_at: p.stop_at.at.map(|s| (s * 100.0).round() as u8),
        held_stop: p.stop_at.held,
        class: sh.class,
        cwd: Some(p.cwd.clone()),
        pane,
        choice: sh.choice.clone(),
    }
}

/// What `helper.start` answers for helper `sid`, started as planned.
pub(super) fn answer(s: &Shared, (p, sh): (&Place, &Shape), (sid, name): (u64, &str), preparing: bool, (resume, note): (Resume, Option<String>)) -> Value {
    let a = &sh.a;
    let mut v = obj([
        ("name", name.into()),
        ("id", (sid as i64).into()),
        ("state", if preparing { "preparing" } else { "running" }.into()),
        ("agent", a.agent.as_str().into()),
        ("account", p.account.label().into()),
        ("model", a.model.clone().unwrap_or_else(|| "default".into()).into()),
        ("mode", sh.mode.as_str().into()),
        ("class", sh.class.map_or("unknown", Mode::as_str).into()),
        ("isolation", a.isolation.as_str().into()),
        ("result_path", s.result_path(sid).display().to_string().into()),
        ("others_in_cwd", Value::Arr(others::others_in(&p.cwd, &[sh.parent_name.clone(), name.to_string()]))),
    ]);
    if let Some(stop) = p.stop_at.at {
        v.set("stop_at", ((stop * 100.0).round() as i64).into());
    }
    if let Some(past) = &p.past_stop {
        v.set("placement", past.as_str().into());
    }
    if let Some(n) = note {
        v.set("note", n.into());
    }
    if let Resume::Id(id) = resume {
        v.set("resumed", id.into());
    }
    // its claude has not reported yet: effective is read by helper.list
    if let Some(h) = s.table().map.get(&sid) {
        for (k, x) in effort::report(h, None) {
            v.set(k, x);
        }
    }
    v
}
