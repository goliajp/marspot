//! `helper.start`, `helper.list`, `helper.stop` on the control socket's
//! threads.

use std::path::Path;
use std::sync::Arc;

use marspot_peer::control::{AgentKind, ErrorCode, HelperExtend, HelperStartArgs, HelperStop, Isolation, Reject, sha256};
use marspot_peer::envelope::Mode;
use marspot_peer::json::{Value, obj};

use super::table::{Event, Helper, Started};
use super::{Shared, caller_kind, container, launch, model_pick, records, resume, stop_all};
use crate::plugins::handoff::launch_line::Resume;
use crate::pane_control::helpers_port::{HelperService, Port};

#[path = "others.rs"]
mod others;
#[path = "codex_start.rs"]
pub(super) mod codex_start;
#[path = "begin.rs"]
pub(super) mod begin;
use others::others_in;

pub(super) struct Service(pub Arc<Shared>);

fn internal(e: impl std::fmt::Display) -> Reject {
    Reject::new(ErrorCode::Internal, e.to_string())
}

/// How long pane `sid` has printed nothing, by when its byte log was
/// last written; None when it has none.
pub(super) fn quiet_ms(sid: u64, now_ms: u64) -> Option<u64> {
    let dir = std::fs::read_dir(marspot_term::session_registry::session_dir(sid)).ok()?;
    let logs = dir.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("bytelog"));
    // the segments of one log: the one in use was written last
    let at = logs.filter_map(|e| e.metadata().ok()?.modified().ok()).max()?;
    Some(now_ms.saturating_sub(at.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as u64))
}

/// What `helper.list` says `h` is doing.
pub(super) fn state_of(h: &Helper) -> &'static str {
    if h.preparing {
        "preparing"
    } else if h.delivered_ms.is_none() {
        "starting"
    } else if h.noticed {
        "stopped"
    } else {
        "running"
    }
}

pub(super) fn first_line(task: &str) -> String {
    task.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().chars().take(120).collect()
}

impl Service {
    /// Write the task and the script; the result file's path.
    fn write_files(&self, sid: u64, a: &HelperStartArgs, (parent, by_result): (&str, bool), cwd: &str, account: &launch::Account, (mode, own): (&str, &[String]), resume: Resume, deferred: bool) -> Result<(), Reject> {
        let dir = self.0.dir_of(sid);
        std::fs::create_dir_all(&dir).map_err(internal)?;
        let (task_file, result) = (dir.join("task.md"), dir.join("result.md"));
        let mut flags = launch::with_dir(a.agent, own.to_vec(), &dir);
        flags.extend(launch::tool_flags(a.agent, mode, &account.home));
        let script = launch::run_script(a.agent, account, a.model.as_deref(), &flags, resume, (!deferred).then_some(task_file.as_path()))?;
        std::fs::write(&task_file, launch::task_text(parent, cwd, a.budget_minutes, &result, &a.task, by_result)).map_err(internal)?;
        std::fs::write(dir.join("run.sh"), &script).map_err(internal)?;
        if let Some(l) = script.lines().nth(1).and_then(|line| crate::plugins::launches::Launch::of_line("helper", sid, line)) {
            crate::plugins::launches::announce(&l);
        }
        Ok(())
    }

    /// Undo a start that failed after its pane opened.
    fn abandon(&self, port: &mut Port, sid: u64, r: Reject) -> Reject {
        let _ = port.close(sid);
        self.0.record(sid, Event::Stopped { exited: false });
        self.0.sweep_dirs();
        r
    }
}

impl HelperService for Service {
    fn start(&self, port: &mut Port, a: &HelperStartArgs) -> Result<Value, Reject> {
        // a model filled in below (Fable by default, the parent's) gives
        // way to the ordinary pick where it fits no account; one asked for
        // is never given up
        let named = a.model.is_some();
        let defaulted = launch::with_default_model(a);
        // the allocation said a plain model costs less: the parent's
        // Fable or 1M context is not inherited past that
        let plain = launch::decides_fable(a) && defaulted.is_none();
        let a = defaulted.as_ref().unwrap_or(a);
        let parent = match &a.parent {
            Some(p) => port.target(p)?,
            None => port.caller().ok_or_else(|| Reject::new(ErrorCode::BadRequest, "from outside the panes, name the helper's `parent` pane"))?,
        };
        let early = model_pick::early(a, parent, plain);
        let a = early.as_ref().unwrap_or(a);
        let cwd = a.cwd.clone().or_else(|| port.cwd_of(parent)).ok_or_else(|| Reject::new(ErrorCode::BadRequest, "no `cwd`, and the parent pane's is not known"))?;
        let choice = a.resume.as_ref().map(|r| resume::choose(&self.0.table(), a.agent, &cwd, r)).transpose()?;
        let (cwd, placed) = resume::placed(a, cwd, choice.as_ref());
        let asked_profile = a.profile.is_some();
        let a = placed.as_ref().unwrap_or(a);
        if !Path::new(&cwd).is_dir() {
            return Err(Reject::new(ErrorCode::BadRequest, format!("{cwd} is not a directory")));
        }
        let mode = launch::mode_of(a.mode.as_deref());
        let boxed = (a.isolation == Isolation::Container).then(|| container::check(a, named, &cwd)).transpose()?;
        let (account, stop_at, past_stop) = match &boxed {
            Some(b) => (b.account.clone(), b.stop_at, None),
            None => launch::pick_account(a.agent, a.profile, a.model.as_deref(), launch::want_of(a, named))?,
        };
        if asked_profile {
            launch::note_asked(a.agent, account.n, a.model.as_deref());
        }
        let (resume, note) = resume::launch_of(choice.as_ref(), a.agent, &cwd, || launch::has_last(a.agent, &account.home, &cwd));
        let late = resume::model_of_conv(a, &account.home, resume).or_else(|| model_pick::late(a, parent, &account.home, &cwd, resume == Resume::Last, plain));
        let a = late.as_ref().unwrap_or(a);
        let parent_name = port.full_name(parent);
        let caller = caller_kind::of(port);
        let parent_class = port.front_of(parent).as_ref().and_then(|f| launch::parent_class::of_front(f, parent));
        // refused here, before a pane opens, when above the parent's class
        let (mode, mut own, class) = launch::modes::resolve(a.agent, mode, parent_class, boxed.is_some())?;
        let host_codex = a.agent == AgentKind::Codex && boxed.is_none();
        let effort = host_codex.then(|| launch::modes::allow::take_effort(&mut own)).flatten();
        let (sid, name) = port.open_shadow(parent, &cwd)?;
        let started = Started {
            parent,
            caller: caller.to_string(),
            agent: a.agent,
            account: account.label(),
            model: a.model.clone().unwrap_or_else(|| "default".into()),
            mode: mode.clone(),
            isolation: a.isolation,
            budget_min: a.budget_minutes,
            task_line: first_line(&a.task),
            task_sha: sha256::digest(a.task.as_bytes()).iter().map(|b| format!("{b:02x}")).collect(),
            label: a.name.clone().unwrap_or_default(),
            title: a.title.as_deref().map(first_line).unwrap_or_default(),
            conv: crate::plugins::peerbus::conversation_of(parent).map(|c| c.id),
            root: Some(self.0.root_over(parent)),
            stop_at: stop_at.map(|s| (s * 100.0).round() as u8),
            class,
            cwd: Some(cwd.clone()),
            pane: name.clone(),
        };
        // written before anything runs in the pane: a shell started over
        // between the two would otherwise find an agent nobody accounts for
        self.0.record(sid, Event::started(started));
        if let Some(id) = resume::seen_conv(choice.as_ref()) {
            self.0.record(sid, Event::OwnConv(id.to_string()));
        }
        let written = match &boxed {
            Some(b) => container::begin(&self.0, sid, a, &parent_name, &mode, b),
            None => self.write_files(sid, a, (&parent_name, launch::by_result(caller, class, parent_class)), &cwd, &account, (&mode, &own), resume, effort.is_some()),
        };
        if let Err(r) = written {
            return Err(self.abandon(port, sid, r));
        }
        let preparing = boxed.as_ref().is_some_and(|b| !b.image_there);
        if preparing {
            self.0.record(sid, Event::Preparing);
            container::prepare(&self.0, sid, a.agent);
        } else if let Err(r) = self.begin(port, sid, a, (&cwd, &parent_name), effort.is_some()) {
            return Err(self.abandon(port, sid, r));
        }
        self.0.watch_result(sid);
        let class_word = class.map_or("unknown", Mode::as_str);
        port.audit("helper.start", sid, &format!("{} {} mode={mode} class={class_word} {}", a.agent.as_str(), account.label(), first_line(&a.task)), "started");
        let mut v = obj([
            ("name", name.clone().into()),
            ("id", (sid as i64).into()),
            ("state", if preparing { "preparing" } else { "running" }.into()),
            ("agent", a.agent.as_str().into()),
            ("account", account.label().into()),
            ("model", a.model.clone().unwrap_or_else(|| "default".into()).into()),
            ("mode", mode.into()),
            ("class", class_word.into()),
            ("isolation", a.isolation.as_str().into()),
            ("result_path", self.0.result_path(sid).display().to_string().into()),
            ("others_in_cwd", Value::Arr(others_in(&cwd, &[parent_name, name]))),
        ]);
        if host_codex {
            let thread = codex_start::bind(&self.0, sid, &account.home, effort.as_deref())
                .map_err(|why| internal(format!("helper {sid} ({}) was launched: {why}; inspect this helper before retrying", v.str_at("name").unwrap_or_default())))?;
            v.set("thread_id", thread.into());
        }
        if let Some(p) = stop_at {
            v.set("stop_at", ((p * 100.0).round() as i64).into());
        }
        if let Some(p) = past_stop {
            v.set("placement", p.into());
        }
        if let Some(n) = note {
            v.set("note", n.into());
        }
        if let Resume::Id(id) = resume {
            v.set("resumed", id.into());
        }
        Ok(v)
    }

    fn list(&self, caller: Option<u64>, all: bool) -> Value {
        let t = self.0.table();
        let now = records::now_ms();
        // a pane opened a moment ago is named only once observed
        let obs = crate::observe::shared().fresh(crate::observe::INTERVAL);
        let rows = t
            .map
            .values()
            .filter(|h| all || Some(h.started.parent) == caller)
            .map(|h| {
                let secs = |ms: u64| Value::from((ms / 1000) as i64);
                let state = state_of(h);
                obj([
                    ("name", crate::pane_control::names::full_name_or_entry(h.sid, &obs).into()),
                    ("id", (h.sid as i64).into()),
                    ("thread_id", h.own_conv.as_deref().map_or(Value::Null, Value::from)),
                    ("parent", crate::pane_control::names::full_name_or_entry(h.started.parent, &obs).into()),
                    ("agent", h.started.agent.as_str().into()),
                    ("model", h.started.model.as_str().into()),
                    ("account", h.account.as_str().into()),
                    ("isolation", h.started.isolation.as_str().into()),
                    ("state", state.into()),
                    ("task", h.started.task_line.as_str().into()),
                    ("label", h.started.label.as_str().into()),
                    ("running_s", secs(now.saturating_sub(h.started_ms))),
                    ("budget_left_s", h.deadline_ms().map_or(Value::Null, |d| secs(d.saturating_sub(now)))),
                    ("quiet_s", quiet_ms(h.sid, now).map_or(Value::Null, secs)),
                    ("result_path", self.0.result_path(h.sid).display().to_string().into()),
                ])
            })
            .collect();
        obj([("helpers", Value::Arr(rows))])
    }

    fn stop(&self, port: &mut Port, which: &HelperStop) -> Result<Value, Reject> {
        let t = self.0.table();
        let sids: Vec<u64> = match which {
            HelperStop::All => {
                let me = port.caller().ok_or_else(|| Reject::new(ErrorCode::BadRequest, "from outside the panes, name the helper to stop"))?;
                t.under(me).map(|h| h.sid).collect()
            }
            HelperStop::Name(n) => {
                let sid = port.target(n)?;
                if !t.map.contains_key(&sid) {
                    return Err(Reject::new(ErrorCode::NoSuchPane, format!("{n} is not a helper")));
                }
                vec![sid]
            }
        };
        if let HelperStop::All = which {
            let me = port.caller().unwrap_or_default();
            let named = sids.into_iter().map(|sid| (sid, port.full_name(sid))).collect();
            return Ok(stop_all::stop_all(&self.0, me, named));
        }
        let mut stopped = Vec::new();
        for sid in sids {
            let name = port.full_name(sid);
            stop_all::stop_one(&self.0, sid, || port.close(sid))?;
            stopped.push(Value::from(name));
        }
        Ok(obj([("stopped", Value::Arr(stopped))]))
    }

    fn extend(&self, port: &mut Port, e: &HelperExtend) -> Result<Value, Reject> {
        super::extend::extend(&self.0, port, e)
    }

    fn stop_sid(&self, port: &mut Port, sid: u64) -> Option<Result<(), Reject>> {
        let is_helper = self.0.table().map.contains_key(&sid);
        is_helper.then(|| stop_all::stop_one(&self.0, sid, || port.close(sid)))
    }

    fn input_seen(&self, sid: u64) {
        self.0.input_seen(sid);
    }
}

#[cfg(test)]
mod tests {
    use marspot::shell_proto::RetireMode;
    use marspot_peer::control::AgentKind;

    use super::super::tests::{feed, shared_at, started, temp};
    use super::*;
    use crate::pane_control::helpers_port;
    use crate::pane_control::tests::panel_act_tests::close_two;

    /// Helper 2, closed on the panel, is stopped: written down, its
    /// directory gone, its pane deleted and not recycled.
    #[test]
    fn helper_panel_close_of_a_helper_stops_it() {
        let _sandbox = marspot_term::test_env::sandbox_state_dir();
        let dir = temp("panel-stop");
        let (s, _rx) = shared_at(&dir);
        feed(&s, 2, vec![Event::started(started(1, "claude", AgentKind::Codex)), Event::TaskDelivered]);
        std::fs::create_dir_all(s.dir_of(2)).unwrap();
        helpers_port::register(Box::new(Service(Arc::clone(&s))));
        let (closed, counts) = close_two();
        assert_eq!(closed, [(2, RetireMode::Delete)]);
        assert_eq!(counts, (1, 0));
        assert!(!s.table().map.contains_key(&2) && !s.dir_of(2).exists());
        let log = std::fs::read_to_string(dir.join("events.log")).unwrap();
        assert!(log.lines().last().is_some_and(|l| l.contains("stopped")), "{log}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
