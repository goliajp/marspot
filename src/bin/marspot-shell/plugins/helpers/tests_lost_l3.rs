//! A lost helper's notice against a real session process for the
//! parent pane: refused while the pane is at its shell, it goes once a
//! stand-in agent there has an inbox, exactly once, also across a start
//! of the shell in between.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use marspot_peer::control::AgentKind;

use super::super::lost;
use super::super::table::Event;
use super::super::tests::{feed, host_with, shared_at, started};
use super::super::work::{self, Job};
use super::super::{Shared, records, tick, timers};
use crate::plugins::l3_support_tests::{L3, Proxy, Root, spawn_l3, until};
use crate::plugins::pty_op::PtyIo;

struct Pane {
    root: Root,
    sid: u64,
    l3: L3,
    proxy: Proxy,
    home: PathBuf,
    _env: marspot_term::test_env::EnvGuard,
}

/// A parent pane on a session process of its own, at its shell, in a
/// state root and home of the test's own; `claude` on its path is a
/// stand-in that only sleeps.
fn parent_pane(tag: &str) -> Option<Pane> {
    if std::env::var_os("MARSPOT_PTY_INTEGRATION").is_none() {
        eprintln!("SKIPPED: needs real session processes — set MARSPOT_PTY_INTEGRATION=1 (bin/test.sh does)");
        return None;
    }
    let root = Root(PathBuf::from(format!("/tmp/ml{tag}-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&root.0);
    let (bin, home, state) = (root.0.join("bin"), root.0.join("home"), root.0.join("state"));
    for d in [&bin, &home.join(".claude/sessions"), &state] {
        std::fs::create_dir_all(d).unwrap();
    }
    let mut env = marspot_term::test_env::EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", &state).set("HOME", &home).set("CLAUDE_CONFIG_DIR", home.join(".claude"));
    std::fs::write(bin.join("claude"), "#!/bin/bash\nexec -a claude /bin/sleep 600\n").unwrap();
    std::fs::set_permissions(bin.join("claude"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let shell = marspot_term::test_env::shell_without_rc_files(&root.0, "/bin/zsh");
    let path = format!("{}:/usr/bin:/bin", bin.display());
    // shm names are one namespace for the login: an id of this process's own
    let sid = u64::from(std::process::id()) * 100_000 + 7;
    let l3 = spawn_l3(sid, &shell, &path, &[]);
    until("the parent's shell", || now().session(sid).and_then(|x| x.shell));
    let proxy = Proxy::of(&l3);
    Some(Pane { root, sid, l3, proxy, home, _env: env })
}

fn now() -> Arc<crate::observe::Observation> {
    crate::observe::shared().fresh(crate::observe::NOW)
}

/// Every line written to an inbox socket at `path`.
fn inbox(path: &Path) -> Arc<Mutex<Vec<String>>> {
    let l = UnixListener::bind(path).unwrap();
    let got = Arc::new(Mutex::new(Vec::new()));
    let g = Arc::clone(&got);
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            for line in BufReader::new(c).lines().map_while(Result::ok) {
                g.lock().unwrap().push(line);
            }
        }
    });
    got
}

/// Start the stand-in claude in the pane and register its inbox, as
/// claude does a moment after it starts.
fn start_claude(p: &Pane, socket: &Path) {
    p.proxy.send(p.sid, b"claude\r").unwrap();
    let pid = until("the stand-in claude", || now().session(p.sid)?.find("claude").map(|c| c.row.pid));
    let rec = format!(r#"{{"pid":{pid},"sessionId":"s{pid}","cwd":"/tmp","messagingSocketPath":"{}","status":"idle"}}"#, socket.display());
    std::fs::write(p.home.join(format!(".claude/sessions/{pid}.json")), rec).unwrap();
}

/// What the plugin's tick and the worker would do for a while: notices
/// to try again, and losses to tell.
fn pump(s: &Arc<Shared>, rx: &std::sync::mpsc::Receiver<Job>, for_: Duration, done: impl Fn() -> bool) {
    let (host, mut in_turn, mut parked) = (host_with(&[]), HashMap::new(), tick::Parked::default());
    let until = Instant::now() + for_;
    while Instant::now() < until && !done() {
        tick::tick(s, &host, &mut in_turn, &mut parked);
        let mut jobs: Vec<Job> = rx.try_iter().collect();
        jobs.extend(timers::due_jobs(s, s.epoch(), records::now_ms(), |_| true));
        for job in jobs {
            match job {
                Job::Redeliver { sid } => {
                    let n = s.lock().undelivered.take(sid);
                    if let Some(n) = n {
                        work::send(s, sid, n);
                    }
                }
                Job::TellLost { sid } => lost::tell(s, sid),
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn told(got: &Mutex<Vec<String>>, mark: &str) -> usize {
    got.lock().unwrap().iter().filter(|l| l.contains(mark)).count()
}

#[test]
fn helpers_a_helper_lost_to_a_restart_is_told_once_to_the_agent_that_comes_back() {
    let Some(p) = parent_pane("r") else { return };
    let log_dir = p.root.0.join("helpers");
    std::fs::create_dir_all(&log_dir).unwrap();
    let (s, rx) = shared_at(&log_dir);
    let helper = p.sid + 1;
    feed(&s, helper, vec![Event::started(started(p.sid, "claude", AgentKind::Codex)), Event::TaskDelivered]);
    std::fs::create_dir_all(s.dir_of(helper)).unwrap();
    std::fs::write(s.result_path(helper), "lost-result-7731").unwrap();
    // the shell starts with the helper's session gone
    super::super::rebuild::rebuild(&s, std::collections::HashSet::new);
    pump(&s, &rx, Duration::from_secs(2), || s.lock().undelivered.holds(helper));
    assert!(s.lock().undelivered.holds(helper), "refused by the parent's shell, and kept");
    // and starts once more before the parent has an agent
    s.park();
    let (s, rx) = shared_at(&log_dir);
    super::super::rebuild::rebuild(&s, std::collections::HashSet::new);
    pump(&s, &rx, Duration::from_secs(2), || s.lock().undelivered.holds(helper));
    assert!(s.lock().undelivered.holds(helper) && s.table().lost.contains_key(&helper));
    let socket = p.root.0.join("i.sock");
    let got = inbox(&socket);
    start_claude(&p, &socket);
    pump(&s, &rx, Duration::from_secs(40), || s.table().lost.is_empty());
    pump(&s, &rx, Duration::from_secs(3), || false);
    assert_eq!(told(&got, "lost-result-7731"), 1, "{:?}", got.lock().unwrap());
    assert_eq!(told(&got, "is gone"), 1);
    assert!(std::fs::read_to_string(&s.log).unwrap().contains("lost_told\thow=delivered"));
    let (s, rx) = shared_at(&log_dir);
    super::super::rebuild::rebuild(&s, std::collections::HashSet::new);
    assert!(!rx.try_iter().any(|j| matches!(j, Job::TellLost { .. })), "not told again at the next start");
    drop(p.l3);
}

#[test]
fn helpers_a_helper_closed_for_no_agent_is_told_once_to_the_next_agent() {
    let Some(p) = parent_pane("n") else { return };
    let log_dir = p.root.0.join("helpers");
    std::fs::create_dir_all(&log_dir).unwrap();
    let (s, rx) = shared_at(&log_dir);
    let helper = p.sid + 2;
    feed(&s, helper, vec![Event::started(started(p.sid, "claude", AgentKind::Codex)), Event::TaskDelivered]);
    let t = records::now_ms();
    s.lock().no_agent.insert(p.sid, t - 11 * 60_000);
    let jobs = timers::due_jobs(&s, s.epoch(), t, |_| true);
    assert!(matches!(jobs.as_slice(), [Job::Lose { .. }]));
    lost::lose(&s, helper);
    assert!(s.table().map.is_empty() && s.lock().undelivered.holds(helper), "closed; the notice waits");
    let socket = p.root.0.join("i.sock");
    let got = inbox(&socket);
    start_claude(&p, &socket);
    pump(&s, &rx, Duration::from_secs(40), || s.table().lost.is_empty());
    pump(&s, &rx, Duration::from_secs(3), || false);
    assert_eq!(told(&got, "no agent for 10 minutes"), 1, "{:?}", got.lock().unwrap());
    drop(p.l3);
}
