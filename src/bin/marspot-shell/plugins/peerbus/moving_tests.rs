//! A pane's session moving to another account, against a real worker:
//! a real process standing in for the TUI, a real inbox and relay, and
//! a stand-in daemon on the home's control socket that writes down what
//! it is asked.

use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use marspot_chan::sync_channel;
use std::time::{Duration, Instant};

use marspot_proc::{self as pidtree, ProcId};
use marspot_peer::envelope::{self, Header, Mode};
use marspot_peer::frame::{self, Inbound, Priority};
use marspot_peer::json::{self, Value};
use marspot_term::test_env::EnvGuard;

use super::bind::Pane;
use super::fake_daemon::{thread, Daemon};
use super::moving::{self, Ask, Held, MoveKind, Verdict};
use super::moving_checks::{queued, running_descendant, Loaded};
use super::worker::{Worker, CHANNEL};

pub(super) const SID: u64 = 7;
pub(super) const T: &str = "01a133f4-8e7b-7331-9630-9c40ff4b467f";

pub(super) struct Rig {
    pub root: PathBuf,
    pub home: PathBuf,
    pub cwd: String,
    pub daemon: Daemon,
    pub tui: Child,
    pub codex: ProcId,
    pub w: Worker,
    _env: EnvGuard,
    /// Last, so it is let go after everything else.
    _turn: std::sync::MutexGuard<'static, ()>,
}

/// A process the way the worker sees a codex TUI: its `CODEX_HOME` and
/// its working directory.
pub(super) fn tui(home: &Path, cwd: &str) -> (Child, ProcId) {
    let child = Command::new("/bin/sleep").arg("60").env("CODEX_HOME", home).current_dir(cwd).spawn().unwrap();
    let id = seen(child.id() as i32);
    (child, id)
}

fn seen(pid: i32) -> ProcId {
    let end = Instant::now() + Duration::from_secs(5);
    while Instant::now() < end {
        if let Some(id) = pidtree::proc_id(pid) {
            return id;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("the stand-in never showed up")
}

/// Socket paths have a 104-byte ceiling, which the system temp
/// directory leaves no room under.
pub(super) fn rig() -> Rig {
    let turn = moving::test_turn();
    let root = PathBuf::from(format!("/tmp/pbm-{}", marspot_peer::rand::hex(6)));
    std::fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let home = root.join("c");
    let cwd = root.join("w");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&cwd).unwrap();
    let cwd = cwd.to_string_lossy().into_owned();
    let mut env = EnvGuard::new();
    env.set("HOME", &root)
        .set("MARSPOT_STATE_DIR", root.join("s"))
        .set("MARSPOT_PEER_BIN", marspot_term::test_env::built_binary("marspot-peer"));
    let daemon = Daemon::start(&home);
    daemon.state.lock().unwrap().threads.push((T.into(), thread(&cwd, None, "idle")));
    let (tui, codex) = tui(&home, &cwd);
    let (tx, rx) = sync_channel(CHANNEL);
    let mut w = Worker::new(tx, rx, root.to_string_lossy().into_owned());
    bind(&mut w, &home, &cwd, codex);
    Rig { root, home, cwd, daemon, tui, codex, w, _env: env, _turn: turn }
}

pub(super) fn bind(w: &mut Worker, home: &Path, cwd: &str, codex: ProcId) {
    bind_as(w, SID, T, home, cwd, codex);
}

pub(super) fn bind_as(w: &mut Worker, sid: u64, thread: &str, home: &Path, cwd: &str, codex: ProcId) {
    let pane = Pane {
        sid,
        home: home.to_path_buf(),
        cwd: cwd.to_string(),
        argv_thread: Some(thread.into()),
        title_thread: None,
        title_moved: false,
        title_expected: false,
        started_ms: 0,
        up_ms: 0,
        alone: true,
    };
    w.bind(&pane, thread, codex, &["codex".into()]).expect("bound");
}

impl Rig {
    pub(super) fn verdict(&mut self) -> Verdict {
        self.verdict_of(false)
    }

    pub(super) fn verdict_of(&mut self, timed: bool) -> Verdict {
        self.verdict_for(if timed { MoveKind::Quota } else { MoveKind::Allocation })
    }

    pub(super) fn verdict_for(&mut self, kind: MoveKind) -> Verdict {
        self.w.on_move(Ask::Begin { sid: SID, codex: self.codex, kind });
        let mut v = moving::verdicts();
        assert_eq!(v.len(), 1, "{v:?}");
        let (sid, codex, verdict) = v.remove(0);
        assert_eq!((sid, codex), (SID, self.codex));
        verdict
    }

    /// Send the pane a message as a peer would and return the receipt
    /// it got back, if any.
    pub(super) fn message(&mut self, id: &str) -> Option<Value> {
        let me = self.root.join(format!("r-{id}.sock"));
        let listener = UnixListener::bind(&me).unwrap();
        let from = format!("uds:{}", me.display());
        let h = Header { from: from.clone(), from_name: Some("peer".into()), from_mode: Some(Mode::Bypass) };
        let line = frame::user_line(&envelope::encode(&h, "hello"), &from, Priority::Next, id);
        let Ok(Inbound::User(f)) = frame::parse_line(&line) else { panic!("a user frame") };
        let key = self.w.bindings[&SID].key;
        self.w.deliver(key, f, None);
        listener.set_nonblocking(true).unwrap();
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end {
            if let Ok((c, _)) = listener.accept() {
                c.set_nonblocking(false).unwrap();
                let mut l = String::new();
                BufReader::new(c).read_line(&mut l).unwrap();
                return Some(json::parse(&l).unwrap());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        None
    }

    fn queue(&self, sql: &str) {
        let db = self.home.join("queue_1.sqlite");
        let ok = Command::new("/usr/bin/sqlite3").arg(&db).arg(sql).status().unwrap().success();
        assert!(ok, "{sql}");
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.w.teardown();
        let _ = self.tui.kill();
        let _ = self.tui.wait();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn a_message_while_moving_is_refused_and_never_reaches_the_old_home() {
    let mut r = rig();
    let home = r.home.clone();
    assert!(matches!(r.verdict(), Verdict::Go { thread, home: h, .. } if thread == T && h == home));
    let receipt = r.message("m1").expect("the sender is told");
    assert_eq!(receipt.str_at("status_detail"), Some("refused"), "{}", receipt.to_json());
    assert_eq!(receipt.str_at("orig_msg_id"), Some("m1"));
    assert_eq!(r.daemon.asked("thread/queue/add"), 0, "nothing queued in the home being left");
    assert_eq!(r.verdict(), Verdict::Held(Held::Moving), "one move at a time");

    // the move did not happen and the TUI is still there: unmarked
    let resumed = r.daemon.asked("thread/resume");
    r.w.on_move(Ask::End { sid: SID, codex: r.codex });
    assert_eq!(r.message("m2"), None, "an accepted message gets no receipt");
    assert_eq!(r.daemon.asked("thread/queue/add"), 1);
    assert_eq!(r.daemon.asked("thread/resume"), resumed + 1, "subscribed again");
    assert!(r.w.bindings[&SID].subscribed);
}

#[test]
fn a_delayed_end_does_not_cancel_the_current_process_switch() {
    let mut r = rig();
    assert!(matches!(r.verdict(), Verdict::Go { .. }));
    let obsolete = marspot_proc::ProcId { start_us: r.codex.start_us - 1, ..r.codex };
    r.w.on_move(moving::Ask::End { sid: SID, codex: obsolete });
    assert!(r.w.moving(SID));
    assert_eq!(r.w.moves.releases[&SID].codex, r.codex);
}

#[test]
fn the_new_process_binds_unmarked_and_is_told_to_go_on() {
    let mut r = rig();
    assert!(matches!(r.verdict(), Verdict::Go { .. }));
    // the old TUI ends; its binding goes, and the mark with it
    let _ = r.tui.kill();
    let _ = r.tui.wait();
    let old = r.w.bindings.remove(&SID).unwrap();
    r.w.unbind(SID, old);
    let (tui, codex) = tui(&r.home, &r.cwd.clone());
    r.tui = tui;
    r.codex = codex;
    bind(&mut r.w, &r.home.clone(), &r.cwd.clone(), codex);
    assert_eq!(r.daemon.asked("thread/queue/add"), 1, "the go-on sentence");
    assert_eq!(r.message("m3"), None, "the new binding takes mail");
    assert_eq!(r.daemon.asked("thread/queue/add"), 2);
}

#[test]
fn a_session_at_work_does_not_move() {
    let mut r = rig();
    r.daemon.state.lock().unwrap().threads[0].1 = thread(&r.cwd, None, "active");
    assert_eq!(r.verdict(), Verdict::Held(Held::Busy));
    r.daemon.state.lock().unwrap().threads[0].1 = thread(&r.cwd, None, "idle");
    r.w.bindings.get_mut(&SID).unwrap().active_turn = Some("turn-1".into());
    assert_eq!(r.verdict(), Verdict::Held(Held::Busy), "a turn the worker saw start");
    // not marked: mail still goes in
    assert_eq!(r.message("m4"), None);
    assert_eq!(r.daemon.asked("thread/queue/add"), 1);
}

#[test]
fn a_confirmed_system_error_still_checks_for_pending_work() {
    let mut r = rig();
    let child = "01a133f4-0000-7331-9630-9c40ff4b467f";
    r.daemon.state.lock().unwrap().threads[0].1 = thread(&r.cwd, None, "systemError");
    assert_eq!(r.verdict(), Verdict::Held(Held::Unknown));
    let refused = marspot_peer::json::parse(r#"{"id":"last","status":"failed","error":{"codexErrorInfo":"usageLimitExceeded"}}"#).unwrap();
    {
        let mut d = r.daemon.state.lock().unwrap();
        d.read_turns.push((T.into(), marspot_peer::json::Value::Arr(vec![refused])));
        d.threads.push((child.into(), thread(&r.cwd, Some(T), "active")));
    }
    assert_eq!(r.verdict(), Verdict::Held(Held::ChildRunning));
    r.daemon.state.lock().unwrap().threads.retain(|(id, _)| id != child);
    r.queue(&format!("create table queued_items (thread_id text); insert into queued_items values ('{T}');"));
    assert_eq!(r.verdict(), Verdict::Held(Held::Queued));
    r.queue("delete from queued_items;");
    assert!(matches!(r.verdict(), Verdict::Go { .. }));
    assert_eq!(r.daemon.asked("turn/interrupt"), 0);
}

#[test]
fn a_timed_move_goes_over_a_turn_and_interrupts_it() {
    let mut r = rig();
    r.daemon.state.lock().unwrap().threads[0].1 = thread(&r.cwd, None, "active");
    r.w.bindings.get_mut(&SID).unwrap().active_turn = Some("turn-1".into());
    // a sub-agent at work, its own sub-agent at work, and one at rest
    let (c, g, idle) = ("01a133f4-0000-7331-9630-9c40ff4b467f", "01a133f4-0001-7331-9630-9c40ff4b467f", "01a133f4-0002-7331-9630-9c40ff4b467f");
    {
        let mut s = r.daemon.state.lock().unwrap();
        s.threads.push((c.into(), thread(&r.cwd, Some(T), "active")));
        s.threads.push((g.into(), thread(&r.cwd, Some(c), "active")));
        s.threads.push((idle.into(), thread(&r.cwd, Some(T), "idle")));
        s.turns = vec![(c.into(), "turn-c".into()), (g.into(), "turn-g".into())];
    }
    assert!(matches!(r.verdict_of(true), Verdict::Go { .. }), "told a minute before, it goes");
    assert_eq!(r.daemon.state.lock().unwrap().interrupted, [T, c, g], "the turn and every sub-agent at work, which would spend on the old account");
    assert_eq!(r.daemon.asked("thread/unsubscribe"), 1);
}

#[test]
fn a_sub_agent_at_work_holds_the_move() {
    let mut r = rig();
    let child = thread(&r.cwd, Some(T), "active");
    r.daemon.state.lock().unwrap().threads.push(("01a133f4-0000-7331-9630-9c40ff4b467f".into(), child));
    assert_eq!(r.verdict(), Verdict::Held(Held::ChildRunning));
}

#[test]
fn mail_queued_in_the_old_home_holds_the_move() {
    let mut r = rig();
    r.queue(
        "create table queued_items (id text primary key not null, thread_id text not null, payload_json text not null, \
         queue_order integer not null, created_at_ms integer not null, updated_at_ms integer not null);",
    );
    r.queue(&format!("insert into queued_items values ('q1', '{T}', '{{}}', 0, 0, 0);"));
    assert_eq!(r.verdict(), Verdict::Held(Held::Queued));
    assert_eq!(queued(&r.home, "01a133f4-0000-7331-9630-9c40ff4b467f"), Ok(0), "another thread's mail is not this one's");
    r.queue("delete from queued_items;");
    assert!(matches!(r.verdict(), Verdict::Go { .. }));
}

#[test]
fn a_queue_that_cannot_be_read_holds_the_move() {
    let mut r = rig();
    r.queue("create table other (x);");
    assert_eq!(r.verdict(), Verdict::Held(Held::Unknown));
}

fn t(id: &str, parent: Option<&str>, status: Option<&str>) -> Loaded {
    Loaded { id: id.into(), parent: parent.map(Into::into), status: status.map(Into::into) }
}

#[test]
fn a_grandchild_at_work_holds_the_move_and_a_stranger_does_not() {
    let mut loaded = vec![t("T", None, Some("idle")), t("C", Some("T"), Some("idle")), t("G", Some("C"), Some("active"))];
    assert!(running_descendant(&loaded, "T"));
    loaded[2].status = Some("idle".into());
    assert!(!running_descendant(&loaded, "T"));
    loaded.push(t("X", Some("other"), Some("active")));
    assert!(!running_descendant(&loaded, "T"), "another session's sub-agent");
    loaded.push(t("Y", Some("T"), None));
    assert!(running_descendant(&loaded, "T"), "a child with no status counts as working");
}

#[path = "turn_heard_tests.rs"]
mod turn_heard_tests;
