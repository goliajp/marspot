//! `helper.start`, `helper.list`, `helper.stop` on the control socket's
//! threads.

use std::sync::Arc;

use marspot_peer::control::{AgentKind, ErrorCode, HelperExtend, HelperStartArgs, HelperStop, Reject};
use marspot_peer::envelope::Mode;
use marspot_peer::json::{Value, obj};

use super::plan::{self, effort, role};
use super::table::{Event, Helper};
use super::{Shared, container, launch, records, resume, stop_all};
use crate::plugins::handoff::launch_line::Resume;
use crate::pane_control::helpers_port::{HelperService, Port};

#[path = "codex_start.rs"]
pub(super) mod codex_start;
#[path = "begin.rs"]
pub(super) mod begin;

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
    fn write_files(&self, sid: u64, a: &HelperStartArgs, (parent, by_result): (&str, bool), cwd: &str, account: &launch::Account, (mode, own, role): (&str, &[String], Option<&role::Prepared>), resume: Resume, deferred: bool) -> Result<(), Reject> {
        let dir = self.0.dir_of(sid);
        std::fs::create_dir_all(&dir).map_err(internal)?;
        let (task_file, result) = (dir.join("task.md"), dir.join("result.md"));
        let mut flags = launch::with_dir(a.agent, own.to_vec(), &dir);
        flags.extend(launch::tool_flags(a.agent, mode, &account.home));
        if let Some(r) = role {
            flags.extend(role::write(r, &dir)?);
        }
        let script = launch::run_script(a.agent, account, a.model.as_deref(), &flags, resume, (!deferred).then_some(task_file.as_path()))?;
        let tracked = (a.agent == AgentKind::Codex).then(|| codex_start::track_launch(&script));
        std::fs::write(&task_file, launch::task_text(parent, cwd, a.budget_minutes, &result, &a.task, by_result)).map_err(internal)?;
        std::fs::write(dir.join("run.sh"), tracked.as_ref().unwrap_or(&script)).map_err(internal)?;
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
        let p = plan::place(&self.0, port, a)?;
        let (resume, note) = resume::launch_of(p.choice.as_ref(), p.a.agent, &p.cwd, || launch::has_last(p.a.agent, &p.account.home, &p.cwd));
        let sh = plan::shape(&p, port, resume)?;
        let (a, deferred) = (&sh.a, sh.codex_effort.is_some());
        let (sid, name) = port.open_shadow(p.parent, &p.cwd)?;
        // written before anything runs in the pane: a shell started over
        // between the two would otherwise find an agent nobody accounts for
        self.0.record(sid, Event::started(plan::started(&self.0, &p, &sh, name.clone())));
        if let Some(id) = resume::seen_conv(p.choice.as_ref()) {
            self.0.record(sid, Event::OwnConv(id.to_string()));
        }
        let written = match &p.boxed {
            Some(b) => container::begin(&self.0, sid, a, &sh.parent_name, &sh.mode, b),
            None => self.write_files(sid, a, (&sh.parent_name, launch::by_result(sh.caller, sh.class, sh.parent_class)), &p.cwd, &p.account, (&sh.mode, &sh.own, sh.role.as_ref()), resume, deferred),
        };
        if let Err(r) = written {
            return Err(self.abandon(port, sid, r));
        }
        let preparing = p.boxed.as_ref().is_some_and(|b| !b.image_there);
        if preparing {
            self.0.record(sid, Event::Preparing);
            container::prepare(&self.0, sid, a.agent);
        } else if let Err(r) = self.begin(port, sid, a, (&p.cwd, &sh.parent_name), deferred) {
            return Err(self.abandon(port, sid, r));
        }
        self.0.watch_result(sid);
        let class_word = sh.class.map_or("unknown", Mode::as_str);
        port.audit("helper.start", sid, &format!("{} {} mode={} class={class_word} {}", a.agent.as_str(), p.account.label(), sh.mode, first_line(&a.task)), "started");
        let mut v = plan::answer(&self.0, (&p, &sh), (sid, &name), preparing, (resume, note));
        if sh.host_codex {
            let delivery = codex_start::bind(&self.0, sid, &p.account.home, sh.codex_effort.as_deref()).and_then(|(thread, delivery)| {
                v.set("thread_id", thread.into());
                delivery
            });
            if let Err(why) = delivery {
                v.set("state", "starting".into());
                v.set("startup_warning", format!("{why}; inspect helper {sid} ({name})").into());
            }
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
                let mut row = obj([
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
                ]);
                for (k, x) in effort::report(h, effort::observed(h)) {
                    row.set(k, x);
                }
                if codex_start::pending(&self.0, h) {
                    row.set("task_delivery", "unknown".into());
                }
                row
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
