//! A Codex session as a recipient, against the real message process: a
//! real worker with its inbox kept by that process, a stand-in daemon
//! for the Codex app-server, and a stand-in Claude session in another
//! pane that asks.  The case of a lost answer is played through: the asker's
//! session restarts while the Codex pane is busy, the shell replaces its
//! image while the turn that takes the question up runs and ends, and
//! the answer still reaches the asking pane, once.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use marspot_chan::{Receiver, channel, sync_channel};
use marspot_peer::envelope::{self, Header, Mode};
use marspot_peer::frame::{self, Priority};
use marspot_peer::json::{self, Value, parse};
use marspot_peer::panes::{self, Pane, Table};
use marspot_term::test_env::EnvGuard;

use super::fake_daemon::{Daemon, thread};
use super::moving_tests::{bind_as, tui};
use super::worker::{Event, Worker, CHANNEL};

pub(super) const SID: u64 = 21;
pub(super) const T: &str = "01a133f4-8e7b-7331-9630-9c40ff4b4672";
pub(super) const ASKER: u16 = 4751;
pub(super) const CODEX: u16 = 2002;

pub(super) struct World {
    pub(super) root: PathBuf,
    pub(super) home: PathBuf,
    cwd: String,
    pub(super) daemon: Daemon,
    codex: marspot_proc::ProcId,
    tui: Child,
    mail: Child,
    _env: EnvGuard,
    _turn: std::sync::MutexGuard<'static, ()>,
}

/// A stand-in Claude session: a live process with a registry record
/// and a socket whose lines arrive on the receiver.
pub(super) struct Claude {
    proc: Child,
    pub(super) socket: PathBuf,
    got: Receiver<String>,
}

impl Claude {
    pub(super) fn start(w: &World, tag: &str) -> Claude {
        let proc = Command::new("/bin/sleep").arg("60").spawn().unwrap();
        let pid = proc.id() as i32;
        let start = wait(|| marspot_peer::proc::lstart(pid)).expect("the stand-in shows up");
        let socket = w.root.join(format!("{tag}.sock"));
        let listener = UnixListener::bind(&socket).unwrap();
        let rec = format!(r#"{{"pid":{pid},"procStart":"{start}","sessionId":"{tag}","messagingSocketPath":"{}"}}"#, socket.display());
        std::fs::write(w.root.join(".claude").join("sessions").join(format!("{pid}.json")), rec).unwrap();
        let (tx, got) = channel();
        marspot_term::threads::spawn(move || {
            for c in listener.incoming().flatten() {
                for l in BufReader::new(c).lines().map_while(Result::ok) {
                    let _ = tx.send(l);
                }
            }
        });
        Claude { proc, socket, got }
    }

    fn end(&mut self, w: &World) {
        self.stop();
        let _ = std::fs::remove_file(w.root.join(".claude").join("sessions").join(format!("{}.json", self.proc.id())));
    }

    fn stop(&mut self) {
        let _ = self.proc.kill();
        let _ = self.proc.wait();
    }


    /// What arrives within a few seconds.
    pub(super) fn next(&self, secs: u64) -> Option<Value> {
        self.got.recv_timeout(Duration::from_secs(secs)).ok().map(|l| json::parse(&l).unwrap())
    }
}

impl Drop for Claude {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(super) fn wait<T>(mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(v) = f() {
            return Some(v);
        }
        if Instant::now() > until {
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn mail_dir() -> PathBuf {
    super::mail_proc::dir()
}

pub(super) fn world() -> World {
    let turn = super::moving::test_turn();
    let root = PathBuf::from(format!("/tmp/pbc-{}", marspot_peer::rand::hex(6)));
    std::fs::create_dir_all(root.join(".claude").join("sessions")).unwrap();
    let root = root.canonicalize().unwrap();
    let home = root.join("c");
    let cwd = root.join("w");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&cwd).unwrap();
    let mut env = EnvGuard::new();
    env.set("HOME", &root).set("MARSPOT_STATE_DIR", root.join("s")).set("MARSPOT_PEER_BIN", marspot_term::test_env::built_binary("marspot-peer")).remove("CLAUDE_CONFIG_DIR");
    let err = std::fs::File::create(root.join("mail.err")).unwrap();
    let mail = Command::new(marspot_term::test_env::built_binary("marspot-mail")).arg(mail_dir()).arg(std::process::id().to_string()).stdout(std::process::Stdio::null()).stderr(err).spawn().unwrap();
    wait(|| UnixStream::connect(marspot_peer::mail::run::ctl_path(&mail_dir())).ok()).expect("the message process answers");
    let daemon = Daemon::start(&home);
    let cwd = cwd.to_string_lossy().into_owned();
    daemon.state.lock().unwrap().threads.push((T.into(), thread(&cwd, None, "idle")));
    let (tui, codex) = tui(&home, &cwd);
    World { root, home, cwd, daemon, codex, tui, mail, _env: env, _turn: turn }
}

impl Drop for World {
    fn drop(&mut self) {
        // asked to stop, it ends the relays it keeps
        let _ = marspot_peer::mail::report::ask(&mail_dir(), r#"{"op":"stop"}"#);
        if wait(|| self.mail.try_wait().ok().flatten()).is_none() {
            let _ = self.mail.kill();
            let _ = self.mail.wait();
        }
        let _ = self.tui.kill();
        let _ = self.tui.wait();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl World {
    /// The shell's worker, its codex pane bound.
    pub(super) fn worker(&self) -> Worker {
        let (tx, rx) = sync_channel(CHANNEL);
        let mut w = Worker::new(tx, rx, self.root.to_string_lossy().into_owned());
        bind_as(&mut w, SID, T, &self.home, &self.cwd, self.codex);
        w
    }

    pub(super) fn addr(&self, code: u16) -> String {
        panes::address_for(&self.root, &self.root.to_string_lossy(), code).to_string_lossy().into_owned()
    }

    /// The pane table as the shell writes it, told to the message process.
    pub(super) fn panes(&self, w: &mut Worker, asker: &Claude) {
        let b = &w.bindings[&SID];
        let pane = |name: &str, code: u16, pid: i32, socket: String, agent: &str, sid: u64| Pane {
            name: name.into(),
            pid,
            socket,
            code: Some(code),
            base: Some(name.into()),
            agent: Some(agent.into()),
            shadow: false,
            routed: false,
            sid: Some(sid),
            address: Some(self.addr(code)),
        };
        let table = vec![
            pane("asker", ASKER, asker.proc.id() as i32, asker.socket.display().to_string(), "claude", 11),
            pane("worker", CODEX, b.record.pid, b.inbox.path.display().to_string(), "codex", SID),
        ];
        let me = std::process::id() as i32;
        panes::write(&Table { owner: w.owner.clone(), pid: me, proc_start: marspot_peer::proc::lstart(me).unwrap(), panes: table.clone() }).unwrap();
        w.pane_table = table;
        assert!(super::mail_client::tell_panes(&mail_dir(), &w.owner, &[CODEX, ASKER], false));
    }

    /// The message process replaced as a newer shell replaces it: asked
    /// to stop keeping its relays, and a new one started on the same
    /// record.
    pub(super) fn replace_mail(&mut self) {
        let _ = marspot_peer::mail::report::ask(&mail_dir(), r#"{"op":"stop","keep":true}"#);
        assert!(wait(|| self.mail.try_wait().ok().flatten()).is_some(), "the old message process ended");
        let err = std::fs::OpenOptions::new().append(true).open(self.root.join("mail.err")).unwrap();
        self.mail = Command::new(marspot_term::test_env::built_binary("marspot-mail")).arg(mail_dir()).arg(std::process::id().to_string()).stdout(std::process::Stdio::null()).stderr(err).spawn().unwrap();
        wait(|| UnixStream::connect(marspot_peer::mail::run::ctl_path(&mail_dir())).ok()).expect("the new message process answers");
    }

    pub(super) fn ask(&self, req: &str) -> Value {
        marspot_peer::mail::report::ask(&mail_dir(), req).unwrap()
    }

    pub(super) fn phase(&self, id: &str) -> Option<String> {
        let open = self.ask(r#"{"op":"open"}"#);
        open.get("open").unwrap().arr().iter().find(|m| m.str_at("id") == Some(id)).and_then(|m| m.str_at("phase").map(str::to_string))
    }
}

/// What reached the worker's inboxes, handed to Codex as the worker's
/// loop would.
pub(super) fn pump(w: &mut Worker, want: usize) {
    let mut n = 0;
    let until = Instant::now() + Duration::from_secs(10);
    while n < want && Instant::now() < until {
        if let Ok(Event::Inbound { key, frame, peer_pid }) = w.rx.recv_timeout(Duration::from_millis(200)) {
            w.deliver(key, frame, peer_pid);
            n += 1;
        }
    }
    assert_eq!(n, want, "frames that reached the codex inbox");
}

fn question(from: &Claude, id: &str) -> String {
    let f = format!("uds:{}", from.socket.display());
    let h = Header { from: f.clone(), from_name: Some("asker".into()), from_mode: Some(Mode::Bypass) };
    frame::user_line(&envelope::encode(&h, "how is the mail migration going?"), &f, Priority::Next, id)
}

pub(super) fn send(path: &str, line: &str) {
    UnixStream::connect(path).unwrap().write_all(line.as_bytes()).unwrap();
}

pub(super) fn content(v: &Value) -> envelope::Parsed {
    envelope::parse(v.at(&["message", "content"]).and_then(Value::str).unwrap()).unwrap()
}

fn events(id: &str) -> Vec<String> {
    let mut days: Vec<PathBuf> = std::fs::read_dir(mail_dir()).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "log")).collect();
    days.sort();
    days.iter()
        .flat_map(|d| std::fs::read_to_string(d).unwrap().lines().map(str::to_string).collect::<Vec<_>>())
        .filter_map(|l| parse(&l).ok())
        .filter(|v| v.str_at("id") == Some(id))
        .map(|v| v.str_at("ev").unwrap().to_string())
        .collect()
}

/// The asker restarted while the Codex pane was busy, the
/// shell updated itself, the turn ended unseen, and the answer went to
/// a socket that no longer existed while the log said it was sent.
#[test]
fn the_answer_reaches_the_asking_pane_across_a_restart_and_a_shell_update() {
    let w0 = world();
    let mut first = Claude::start(&w0, "asker-1");
    let mut w = w0.worker();
    w0.panes(&mut w, &first);

    // the question, at the codex pane's address, queued behind its turn
    send(&w0.addr(CODEX), &question(&first, "q-1201"));
    pump(&mut w, 1);
    assert_eq!(w0.daemon.state.lock().unwrap().client_ids, ["q-1201"], "queued under the record's id");
    assert!(wait(|| (w0.phase("q-1201").as_deref() == Some("handed")).then_some(())).is_some());

    // the asker's session restarts in the same pane
    first.end(&w0);
    let second = Claude::start(&w0, "asker-2");
    w0.panes(&mut w, &second);

    // the shell replaces its image; meanwhile the turn takes the
    // question up and ends, and nobody hears it
    let inbox = w.bindings[&SID].inbox.path.clone();
    drop(w);
    let turns = parse(r#"[{"id":"t1","status":"completed","items":[{"type":"userMessage","clientId":"q-1201"},{"type":"agentMessage","text":"half done","phase":"commentary"},{"type":"agentMessage","text":"the migration is done","phase":"final_answer"}]}]"#).unwrap();
    w0.daemon.state.lock().unwrap().read_turns.push((T.into(), turns));
    let mut w = w0.worker();
    assert_eq!(w.bindings[&SID].inbox.path, inbox, "the inbox kept its path");
    w0.panes(&mut w, &second);
    w.reconcile_codex();

    let a = second.next(10).expect("the answer reached the pane's new session");
    let p = content(&a);
    assert_eq!(p.from.as_deref(), Some(format!("uds:{}", w0.addr(CODEX)).as_str()));
    assert_eq!((p.from_name.as_deref(), p.from_mode), (Some("worker#2002"), Some(Mode::Bypass)));
    assert!(p.body.contains("marspot-in-reply-to: q-1201") && p.body.ends_with("the migration is done"), "{}", p.body);
    assert!(second.next(1).is_none(), "once");

    // the codex session hears its answer arrived
    pump(&mut w, 1);
    let told = w0.daemon.state.lock().unwrap().inputs.last().cloned().unwrap();
    assert!(told.contains("was delivered to") && told.contains("asker"), "{told}");

    // the asker's next turn takes the answer up
    let answer = a.str_at("msg_id").unwrap();
    let tr = w0.root.join("asker-2.jsonl");
    std::fs::write(&tr, format!("{{\"origin\":{{\"kind\":\"peer\",\"msg_id\":\"{answer}\"}}}}\n")).unwrap();
    w0.ask(&format!(r#"{{"op":"turn","pane":"uds:{}","session":"asker-2","event":"seen","transcript":"{}"}}"#, w0.addr(ASKER), tr.display()));
    assert_eq!(w0.phase("q-1201"), None, "read, and closed");
    assert_eq!(events("q-1201"), ["accepted", "attempt", "handed", "started", "turn_ended", "answered", "handed_back", "read"]);
    // the dead session's socket was never written to as if it were sent
    assert!(first.next(1).is_none());
}

/// While the shell listens, the turn's own events carry it: started on
/// the user message with the record's id, the answer relayed at its end
/// unless the turn answered by itself.
#[test]
fn a_turn_heard_live_relays_its_final_answer() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    send(&w0.addr(CODEX), &question(&asker, "q-7"));
    pump(&mut w, 1);
    let note = |m: &str| parse(m).unwrap();
    let home = w0.home.clone();
    w.on_note(&home, &note(&format!(r#"{{"method":"turn/started","params":{{"threadId":"{T}","turn":{{"id":"t7"}}}}}}"#)));
    w.on_note(&home, &note(&format!(r#"{{"method":"item/completed","params":{{"threadId":"{T}","turnId":"t7","item":{{"type":"userMessage","id":"u","clientId":"q-7","content":[]}}}}}}"#)));
    assert_eq!(w0.phase("q-7").as_deref(), Some("started"));
    w.on_note(&home, &note(&format!(r#"{{"method":"item/completed","params":{{"threadId":"{T}","turnId":"t7","item":{{"type":"agentMessage","id":"m","text":"seven","phase":"final_answer"}}}}}}"#)));
    w.on_note(&home, &note(&format!(r#"{{"method":"turn/completed","params":{{"threadId":"{T}","turn":{{"id":"t7","status":"completed"}}}}}}"#)));
    let a = asker.next(10).expect("relayed");
    assert!(content(&a).body.ends_with("seven"));
    assert!(asker.next(1).is_none());
    // the turn took up a queued message: it ended, but not as one the person started
    let ends = w.bindings[&SID].turns.ends.clone();
    assert!(ends.done_at.is_some() && ends.own_done_at.is_none(), "{ends:?}");
    // a turn on what the person typed, which codex gives an id of its own
    w.on_note(&home, &note(&format!(r#"{{"method":"turn/started","params":{{"threadId":"{T}","turn":{{"id":"t8"}}}}}}"#)));
    w.on_note(&home, &note(&format!(r#"{{"method":"item/completed","params":{{"threadId":"{T}","turnId":"t8","item":{{"type":"userMessage","id":"u2","clientId":"d7c4511a","content":[]}}}}}}"#)));
    w.on_note(&home, &note(&format!(r#"{{"method":"turn/completed","params":{{"threadId":"{T}","turn":{{"id":"t8","status":"completed"}}}}}}"#)));
    assert!(w.bindings[&SID].turns.ends.own_done_at.is_some(), "the person's turn ended");
}


/// The shell replaced its image while a message to the Codex pane was on
/// its way into the pane's inbox: the message process had opened the
/// attempt, and the image that would have queued it was gone.  The new
/// image reads back at once and hands it over again, rather than waiting
/// for the hand-over it never began to settle.
#[test]
fn a_message_in_flight_when_the_image_was_replaced_is_handed_over_again() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    send(&w0.addr(CODEX), &question(&asker, "q-31"));
    let open = |id: &str| {
        let open = w0.ask(r#"{"op":"open"}"#);
        open.get("open").unwrap().arr().iter().find(|m| m.str_at("id") == Some(id)).cloned()
    };
    let attempted = wait(|| open("q-31").filter(|m| m.get("attempt_open").and_then(Value::bool) == Some(true)));
    assert!(attempted.is_some(), "the attempt was opened");

    // the image goes before it read the frame from the inbox
    drop(w);
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    w.reconcile_codex();
    pump(&mut w, 1);
    assert_eq!(w0.daemon.state.lock().unwrap().client_ids, ["q-31"], "queued once, by the new image");
    assert!(wait(|| (w0.phase("q-31").as_deref() == Some("handed")).then_some(())).is_some());
}

/// The update replaces the message process too: the old one opened the
/// attempt and was stopped before the shell handed the message over, the
/// new one starts from the same record, and the new image's worker binds
/// and reads back.  The message is handed over once, by the new image.
#[test]
fn a_message_whose_message_process_was_replaced_mid_hand_over_is_handed_over_once() {
    let mut w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    send(&w0.addr(CODEX), &question(&asker, "q-51"));
    let attempted = wait(|| {
        let open = w0.ask(r#"{"op":"open"}"#);
        open.get("open").unwrap().arr().iter().find(|m| m.str_at("id") == Some("q-51") && m.get("attempt_open").and_then(Value::bool) == Some(true)).cloned()
    });
    assert!(attempted.is_some(), "the attempt was opened");

    // the image goes before it read the frame, and the new image
    // replaces the message process before its worker binds
    drop(w);
    w0.replace_mail();
    let open = w0.ask(r#"{"op":"open"}"#);
    let q = open.get("open").unwrap().arr().iter().find(|m| m.str_at("id") == Some("q-51")).cloned();
    assert_eq!(q.as_ref().and_then(|m| m.get("attempt_open")).and_then(Value::bool), Some(true), "the new process still has it open: {q:?}");
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    w.reconcile_codex();
    pump(&mut w, 1);
    assert_eq!(w0.daemon.state.lock().unwrap().client_ids, ["q-51"], "queued once, by the new image");
    assert!(wait(|| (w0.phase("q-51").as_deref() == Some("handed")).then_some(())).is_some());
    w.reconcile_codex();
    pump(&mut w, 1);
    assert_eq!(w0.daemon.state.lock().unwrap().client_ids, ["q-51"], "not again");
}

/// The earlier image queued the message and went before it could say
/// so, and a turn took it up; the new image cannot read the thread.  A
/// thread that could not be read is not one without turns: nothing is
/// handed over a second time, and the thread is read again later.
#[test]
fn a_thread_that_cannot_be_read_back_hands_nothing_over_twice() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    send(&w0.addr(CODEX), &question(&asker, "q-41"));
    let attempted = wait(|| {
        let open = w0.ask(r#"{"op":"open"}"#);
        open.get("open").unwrap().arr().iter().find(|m| m.str_at("id") == Some("q-41") && m.get("attempt_open").and_then(Value::bool) == Some(true)).cloned()
    });
    assert!(attempted.is_some(), "the attempt was opened");
    drop(w);
    // what the gone image queued, and the turn that took it up
    let turns = parse(r#"[{"id":"t41","status":"inProgress","items":[{"type":"userMessage","clientId":"q-41"}]}]"#).unwrap();
    {
        let mut s = w0.daemon.state.lock().unwrap();
        s.read_turns.push((T.into(), turns));
        s.refused.push("thread/read");
    }
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    w.reconcile_codex();
    let again = w.rx.recv_timeout(Duration::from_secs(2));
    assert!(!matches!(again, Ok(Event::Inbound { .. })), "handed over again while its thread could not be read");
    assert!(w.bindings[&SID].recheck_at.is_some(), "read again later");

    // read again once the thread can be read: the turn has it
    w0.daemon.state.lock().unwrap().refused.clear();
    w.bindings.get_mut(&SID).unwrap().recheck_at = Some(0);
    w.reconcile_codex();
    assert!(wait(|| (w0.phase("q-41").as_deref() == Some("started")).then_some(())).is_some());
    assert!(w0.daemon.state.lock().unwrap().client_ids.is_empty(), "never queued by this image");
}

/// The earlier image's frame did land and a turn took the message up,
/// but the image went before the hand-over was reported.  The new image
/// reads the thread back before anything is handed over again: the turn
/// has it, so it is started, and handed over once.
#[test]
fn a_message_a_turn_took_up_before_the_image_was_replaced_is_not_handed_over_again() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    send(&w0.addr(CODEX), &question(&asker, "q-51"));
    let attempted = wait(|| {
        let open = w0.ask(r#"{"op":"open"}"#);
        open.get("open").unwrap().arr().iter().find(|m| m.str_at("id") == Some("q-51") && m.get("attempt_open").and_then(Value::bool) == Some(true)).cloned()
    });
    assert!(attempted.is_some(), "the attempt was opened");
    drop(w);
    let turns = parse(r#"[{"id":"t51","status":"inProgress","items":[{"type":"userMessage","clientId":"q-51"}]}]"#).unwrap();
    w0.daemon.state.lock().unwrap().read_turns.push((T.into(), turns));
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    w.reconcile_codex();
    assert!(wait(|| (w0.phase("q-51").as_deref() == Some("started")).then_some(())).is_some());
    let again = w.rx.recv_timeout(Duration::from_secs(2));
    assert!(!matches!(again, Ok(Event::Inbound { .. })), "handed over a second time");
    assert!(w0.daemon.state.lock().unwrap().client_ids.is_empty(), "never queued by this image");
}
