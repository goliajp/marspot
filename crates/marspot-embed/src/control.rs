//! The host's own `control.sock`: what an agent in a hosted session
//! reaches when it starts a helper (`marspot-peer helper …`, which reads
//! `MARSPOT_CONTROL`).  It takes the `helper.*` requests and `pane.send`
//! of text, which goes to the named recipient's inbox as a message.
//! The caller is told apart by its process: the hosted session whose
//! shell it runs under is the helper's parent, the helper's class is at
//! most that session's, and it sees and stops only its own helpers; a
//! caller under no hosted session sees only the host's.  A message is
//! sent as the calling session's agent, else as the host.
//! `embed-control` blocks in `accept`.

use std::io::{BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use marspot_json::{Value, obj};
use marspot_peer::control::request::{self, HelperStartArgs, HelperStop, Input, Op, SendArgs};
use marspot_peer::control::{ErrorCode, LineRead, Reject, Response};

use crate::helper_types::{EndWhy, HelperSpec, Parent};
use crate::inner::Inner;
use crate::types::{AccountChoice, Agent, Class, SessionId};

pub(crate) fn bind(inner: &Inner) -> std::io::Result<UnixListener> {
    let path = crate::control_path(&inner.root);
    let _ = std::fs::remove_file(&path);
    UnixListener::bind(path)
}

/// Wake `serve` for good.
pub(crate) fn unbind(inner: &Inner) {
    let path = crate::control_path(&inner.root);
    let _ = UnixStream::connect(&path);
    let _ = std::fs::remove_file(path);
}

pub(crate) fn serve(inner: Arc<Inner>, listener: UnixListener) {
    for conn in listener.incoming() {
        if inner.stop.load(Ordering::Acquire) {
            return;
        }
        if let Ok(conn) = conn {
            let _ = conn.set_read_timeout(Some(Duration::from_secs(5)));
            let caller = caller(&inner, &conn);
            let mut r = BufReader::new(&conn);
            let Ok(LineRead::Line(line)) = marspot_peer::control::read_line(&mut r) else { continue };
            let answer = match request::parse(&line) {
                Ok(req) => answer(&inner, caller, req.op),
                Err(rej) => Response::Err(rej),
            };
            let mut text = answer.to_json();
            text.push('\n');
            let _ = (&conn).write_all(text.as_bytes());
        }
    }
}

/// The hosted session the connecting process runs under.
fn caller(inner: &Inner, conn: &UnixStream) -> Option<SessionId> {
    let mut pid: i32 = 0;
    let mut len = std::mem::size_of::<i32>() as marspot_sys::socklen_t;
    // SAFETY: getsockopt writes at most `len` bytes into `pid`.
    let r = unsafe {
        marspot_sys::getsockopt(conn.as_raw_fd(), marspot_sys::SOL_LOCAL, marspot_sys::LOCAL_PEERPID, (&raw mut pid).cast(), &mut len)
    };
    if r != 0 || pid <= 1 {
        return None;
    }
    let shells: Vec<(i32, u64)> = {
        let t = inner.table();
        t.sessions.keys().filter_map(|&id| Some((crate::l3::read_entry(&inner.root, id)?.shell_child_pid, id))).collect()
    };
    let known = |p: i32| shells.iter().any(|(s, _)| *s == p);
    let shell = marspot_peer::proc::nearest_ancestor(pid, marspot_peer::proc::ppid, known)?;
    shells.iter().find(|(s, _)| *s == shell).map(|(_, id)| SessionId(*id))
}

fn reject(code: ErrorCode, m: impl Into<String>) -> Response {
    Response::Err(Reject::new(code, m))
}

fn answer(inner: &Inner, caller: Option<SessionId>, op: Op) -> Response {
    match op {
        Op::HelperStart(a) => start(inner, caller, a),
        Op::HelperList { .. } => {
            let helpers = crate::helpers::list(inner, |p| visible(caller, p))
                .into_iter()
                .map(|h| {
                    obj([
                        ("name", Value::from(format!("{}.h{}", inner.host.as_str(), h.id.0))),
                        ("agent", Value::from("claude")),
                        ("state", Value::from(format!("{:?}", h.state).to_lowercase())),
                        ("account", Value::from(h.account.map_or("-".to_string(), |p| format!("P{p}")))),
                    ])
                })
                .collect();
            Response::Ok(obj([("helpers", Value::Arr(helpers))]))
        }
        Op::HelperStop(stop) => stop_helpers(inner, caller, stop),
        Op::Send(a) => send(inner, caller, a),
        _ => reject(ErrorCode::Disabled, "a host's control socket takes the helper requests and pane.send only"),
    }
}

/// Whether a caller under `caller` may see a helper under `parent`:
/// its own session's, or the host's for a caller under none.
fn visible(caller: Option<SessionId>, parent: Parent) -> bool {
    match caller {
        Some(c) => parent == Parent::Session(c),
        None => parent == Parent::Host,
    }
}

fn send(inner: &Inner, caller: Option<SessionId>, a: SendArgs) -> Response {
    let Input::Text { text, .. } = a.input else {
        return reject(ErrorCode::BadRequest, "a host's control socket sends text only");
    };
    let me = match caller {
        Some(c) => inner.table().sessions.get(&c.0).and_then(|l| crate::claude::record(&l.meta)),
        None => crate::peer::host_entry(),
    };
    let Some(me) = me else {
        return reject(ErrorCode::NoSuchPane, "the sender has no inbox to be answered at");
    };
    match crate::peer::send_as(&me, &a.target, &text) {
        Ok(()) => Response::Ok(obj([("to", Value::from(a.target.as_str()))])),
        Err(e) => reject(ErrorCode::NoSuchPane, e),
    }
}

fn start(inner: &Inner, caller: Option<SessionId>, a: HelperStartArgs) -> Response {
    let Some(parent) = caller else {
        return reject(ErrorCode::BadRequest, "not from a session this host runs");
    };
    let Some(pm) = inner.table().sessions.get(&parent.0).map(|l| l.meta.clone()) else {
        return reject(ErrorCode::NoSuchPane, "the calling session has ended");
    };
    if !matches!(a.agent, marspot_term::agent::AgentKind::Claude) {
        return reject(ErrorCode::BadRequest, "a host's helpers run claude only so far");
    }
    let Some(model) = a.model.or(pm.model.clone()) else {
        return reject(ErrorCode::BadRequest, "name the helper's model with --model");
    };
    let spec = HelperSpec {
        parent: Parent::Session(parent),
        agent: Agent::Claude,
        model: model.clone(),
        account: a.profile.or(pm.profile).map_or(AccountChoice::Auto, AccountChoice::Profile),
        task: a.task,
        cwd: a.cwd.map_or(pm.cwd.clone(), Into::into),
        class: (a.mode.as_deref() == Some("ask")).then_some(Class::Prompting),
        stop_at: a.stop_at,
        resume: None,
        title: a.title,
        budget: Some(Duration::from_secs(u64::from(a.budget_minutes) * 60)),
        tag: None,
    };
    match crate::helpers::start_helper(inner, spec) {
        Ok(h) => Response::Ok(obj([
            ("name", Value::from(format!("{}.h{}", inner.host.as_str(), h.0))),
            ("id", Value::from(h.0 as i64)),
            ("agent", Value::from("claude")),
            ("model", Value::from(model)),
            ("state", Value::from("starting")),
        ])),
        Err(e) => reject(ErrorCode::SpawnFailed, e.to_string()),
    }
}

fn stop_helpers(inner: &Inner, caller: Option<SessionId>, stop: HelperStop) -> Response {
    let prefix = format!("{}.", inner.host.as_str());
    let ids: Vec<u64> = crate::helpers::list(inner, |p| visible(caller, p))
        .into_iter()
        .filter(|h| match &stop {
            HelperStop::All => true,
            HelperStop::Name(n) => n.strip_prefix(&prefix).unwrap_or(n) == format!("h{}", h.id.0),
        })
        .map(|h| h.id.0)
        .collect();
    let stopped: Vec<Value> = ids
        .into_iter()
        .filter(|&id| crate::helpers::finish(inner, id, EndWhy::Stopped))
        .map(|id| Value::from(format!("{prefix}h{id}")))
        .collect();
    Response::Ok(obj([("stopped", Value::Arr(stopped))]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_caller_sees_only_its_own_session_s_helpers_and_none_only_the_host_s() {
        let (one, two) = (SessionId(1), SessionId(2));
        assert!(visible(Some(one), Parent::Session(one)));
        assert!(!visible(Some(one), Parent::Session(two)));
        assert!(!visible(Some(one), Parent::Host));
        assert!(visible(None, Parent::Host));
        assert!(!visible(None, Parent::Session(one)));
    }
}
