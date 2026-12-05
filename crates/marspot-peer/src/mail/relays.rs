//! The relays (`crate::relay`) the message process starts, one per
//! agent session the shell gives an inbox.
//!
//! They hang under this process, not under the shell: a shell that
//! replaces its image finds each inbox where it was, at the same path,
//! and takes it back (`open` with the same agent and tag).  Each relay
//! is written down in `<dir>/<id>.json`, so a message process that
//! replaces this one keeps them too, and claims each (`relay_life`).  A
//! relay ends when its agent exits, when the shell closes its inbox,
//! when the message process ends for any reason but a hand-over, and
//! when it has gone and no other claims the relay in time.
//!
//! Taking an inbox back never waits for what is passed on to the shell:
//! each inbox's own thread does that (`forward`).

use std::collections::HashMap;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use marspot_term::launch::Child;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use marspot_proc::ProcId;

use crate::json::{self, Value, obj};

use super::budget::Budget;
use super::forward::{Forward, Upstream};

/// Relays kept at once.
pub const MAX_RELAYS: usize = 256;
/// How long a new relay gets to put its sockets up.
const RELAY_START: Duration = Duration::from_secs(5);
/// How long a relay asked to end gets to go.
const RELAY_END: Duration = Duration::from_secs(2);

/// One relay as written down.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub relay: ProcId,
    pub agent: ProcId,
    /// What else names the session (a Codex thread), so the agent
    /// moving to another session gets another inbox.
    pub tag: String,
    pub public: PathBuf,
    pub send: PathBuf,
}

struct Kept {
    row: Row,
    fwd: Arc<Forward>,
    /// Set for a relay this process started, so it can be waited for.
    child: Option<Child>,
}

pub struct Relays {
    dir: PathBuf,
    bin: PathBuf,
    kept: Mutex<HashMap<String, Kept>>,
    budget: Arc<Budget>,
}

/// What `open` asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Open {
    pub agent: ProcId,
    pub tag: String,
    pub public_dir: PathBuf,
    pub upstream: PathBuf,
    /// The shell answers each frame passed on (`forward::ACKS_ACTION`).
    pub acks: bool,
}

impl Open {
    fn upstream(&self) -> Upstream {
        Upstream { path: self.upstream.clone(), acks: self.acks }
    }
}

impl Relays {
    /// The relays an earlier message process wrote down in `dir` and
    /// that still run, claimed for this one; `bin` starts new ones.
    pub fn load(dir: PathBuf, bin: PathBuf, budget: Arc<Budget>) -> io::Result<Relays> {
        std::fs::DirBuilder::new().mode(0o700).recursive(true).create(&dir)?;
        let mut kept = HashMap::new();
        for e in std::fs::read_dir(&dir)?.flatten() {
            let path = e.path();
            if path.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let row = std::fs::read_to_string(&path).ok().and_then(|t| parse(&t));
            match row {
                Some((row, up)) if marspot_proc::proc_id(row.relay.pid) == Some(row.relay) && kept.len() < MAX_RELAYS => {
                    let fwd = Forward::start(inlet(&dir, &row.id), &row.public, row.send.clone(), up, budget.clone())?;
                    if let Err(e) = crate::relay_life::claim(&row.send) {
                        eprintln!("marspot-mail: relay {} not claimed: {e}", row.id);
                    }
                    kept.insert(row.id.clone(), Kept { row, fwd, child: None });
                }
                Some((row, _)) => remove_files(&dir, &row),
                None => drop(std::fs::remove_file(&path)),
            }
        }
        Ok(Relays { dir, bin, kept: Mutex::new(kept), budget })
    }

    /// The inbox for `o.agent` and `o.tag`: the one kept, taken back by
    /// the shell listening at `o.upstream`, or a new one.  The bool says
    /// whether it was kept.
    pub fn open(&self, o: Open) -> Result<(Row, bool), String> {
        let mut kept = self.kept.lock().unwrap();
        self.reap(&mut kept);
        if let Some(k) = kept.values().find(|k| k.row.agent == o.agent && k.row.tag == o.tag) {
            k.fwd.attach(o.upstream());
            write_row(&self.dir, &k.row, Some(&o.upstream())).map_err(|e| e.to_string())?;
            return Ok((k.row.clone(), true));
        }
        if kept.len() >= MAX_RELAYS {
            return Err(format!("{MAX_RELAYS} inboxes are open already"));
        }
        let k = self.start(&o).map_err(|e| e.to_string())?;
        let row = k.row.clone();
        kept.insert(row.id.clone(), k);
        Ok((row, false))
    }

    fn start(&self, o: &Open) -> io::Result<Kept> {
        let id = crate::rand::hex(8);
        let public = o.public_dir.join(format!("{}-{}.sock", o.agent.pid, crate::rand::hex(8)));
        let send = self.dir.join(format!("{id}-send.sock"));
        let fwd = Forward::start(inlet(&self.dir, &id), &public, send.clone(), Some(o.upstream()), self.budget.clone())?;
        let mut child = marspot_term::launch::spawn(Command::new(&self.bin)
            .arg("relay")
            .args([&public, &fwd.inlet, &send])
            .arg(o.agent.pid.to_string()), &marspot_term::launch::Opts { stdin: marspot_term::launch::Io::Null, stdout: marspot_term::launch::Io::Null, ..Default::default() })
            .inspect_err(|_| fwd.close("the inbox could not be opened"))?;
        let deadline = Instant::now() + RELAY_START;
        while !(public.exists() && send.exists()) {
            if Instant::now() > deadline || child.try_wait()?.is_some() {
                let _ = child.kill();
                let _ = child.wait();
                fwd.close("the inbox could not be opened");
                return Err(io::Error::other("the relay did not start"));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let relay = marspot_proc::proc_id(child.id() as i32).ok_or_else(|| io::Error::other("the relay exited"))?;
        let row = Row { id, relay, agent: o.agent, tag: o.tag.clone(), public, send };
        write_row(&self.dir, &row, Some(&o.upstream()))?;
        Ok(Kept { row, fwd, child: Some(child) })
    }

    /// End relay `id`; false when no such relay is kept.
    pub fn close(&self, id: &str) -> bool {
        let k = self.kept.lock().unwrap().remove(id);
        k.map(|k| self.end(k, "the session's inbox closed; nothing was delivered")).is_some()
    }

    /// End every relay: the shell is gone and no image takes them.
    pub fn close_all(&self) {
        let all: Vec<Kept> = self.kept.lock().unwrap().drain().map(|(_, k)| k).collect();
        for k in all {
            self.end(k, "the recipient's marspot has quit; nothing was delivered");
        }
    }

    /// Stop passing frames on, and leave the relays running for the
    /// message process that takes over.
    pub fn hand_over(&self) {
        for k in self.kept.lock().unwrap().values() {
            k.fwd.close("the recipient's marspot is restarting; nothing was delivered");
        }
    }

    pub fn list(&self) -> Vec<Value> {
        let mut kept = self.kept.lock().unwrap();
        self.reap(&mut kept);
        kept.values()
            .map(|k| {
                obj([
                    ("id", k.row.id.as_str().into()),
                    ("relay_pid", i64::from(k.row.relay.pid).into()),
                    ("agent_pid", i64::from(k.row.agent.pid).into()),
                    ("agent_start", (k.row.agent.start_us as i64).into()),
                    ("tag", k.row.tag.as_str().into()),
                    ("public", k.row.public.to_string_lossy().as_ref().into()),
                    ("send", k.row.send.to_string_lossy().as_ref().into()),
                    ("held", (k.fwd.held() as i64).into()),
                ])
            })
            .collect()
    }

    /// Drop the relays that ended by themselves, as their agents did.
    fn reap(&self, kept: &mut HashMap<String, Kept>) {
        let gone: Vec<String> = kept.iter_mut().filter_map(|(id, k)| (!alive(k)).then(|| id.clone())).collect();
        for id in gone {
            let k = kept.remove(&id).expect("listed above");
            self.end(k, "the session has ended; nothing was delivered");
        }
    }

    fn end(&self, mut k: Kept, why: &str) {
        k.fwd.close(why);
        let _ = marspot_proc::signal(k.row.relay, marspot_sys::SIGTERM);
        match k.child.as_mut() {
            Some(c) => drop(c.wait()),
            None => {
                let until = Instant::now() + RELAY_END;
                while marspot_proc::proc_id(k.row.relay.pid) == Some(k.row.relay) && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
        remove_files(&self.dir, &k.row);
    }
}

fn alive(k: &mut Kept) -> bool {
    match k.child.as_mut() {
        Some(c) => matches!(c.try_wait(), Ok(None)),
        None => marspot_proc::proc_id(k.row.relay.pid) == Some(k.row.relay),
    }
}

fn inlet(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}-in.sock"))
}

fn remove_files(dir: &Path, row: &Row) {
    for p in [row.public.clone(), row.send.clone(), inlet(dir, &row.id), dir.join(format!("{}.json", row.id))] {
        let _ = std::fs::remove_file(p);
    }
}

fn write_row(dir: &Path, row: &Row, upstream: Option<&Upstream>) -> io::Result<()> {
    let mut v = obj([
        ("id", row.id.as_str().into()),
        ("relay_pid", i64::from(row.relay.pid).into()),
        ("relay_start", (row.relay.start_us as i64).into()),
        ("agent_pid", i64::from(row.agent.pid).into()),
        ("agent_start", (row.agent.start_us as i64).into()),
        ("tag", row.tag.as_str().into()),
        ("public", row.public.to_string_lossy().as_ref().into()),
        ("send", row.send.to_string_lossy().as_ref().into()),
    ]);
    if let Some(up) = upstream {
        v.set("upstream", up.path.to_string_lossy().as_ref().into());
        if up.acks {
            v.set("acks", true.into());
        }
    }
    let tmp = dir.join(format!(".{}.json.tmp", row.id));
    std::fs::write(&tmp, v.to_json())?;
    std::fs::rename(&tmp, dir.join(format!("{}.json", row.id)))
}

fn parse(text: &str) -> Option<(Row, Option<Upstream>)> {
    let v = json::parse(text).ok()?;
    let pid = |k: &str| v.get(k).and_then(Value::i64).and_then(|p| i32::try_from(p).ok());
    let start = |k: &str| v.get(k).and_then(Value::i64).map(|s| s as u64);
    let id = v.str_at("id").filter(|s| s.len() == 8 && s.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let row = Row {
        id: id.to_string(),
        relay: ProcId { pid: pid("relay_pid")?, start_us: start("relay_start")? },
        agent: ProcId { pid: pid("agent_pid")?, start_us: start("agent_start")? },
        tag: v.str_at("tag")?.to_string(),
        public: PathBuf::from(v.str_at("public")?),
        send: PathBuf::from(v.str_at("send")?),
    };
    let acks = v.get("acks").and_then(Value::bool) == Some(true);
    Some((row, v.str_at("upstream").map(|p| Upstream { path: PathBuf::from(p), acks })))
}
