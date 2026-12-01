//! marspot's pane names, as every messaging party reads them.
//!
//! A session in a marspot pane can be addressed by the pane's name
//! (`gds`, `spg#3381`) whatever the session calls itself.  marspot keeps
//! that table and nobody else writes it: one file per marspot, in each
//! registry directory, beside the records -- the one place the Codex
//! MCP server, the Claude Code hook and the command line all look,
//! whatever state directory marspot itself was started with.  The dot
//! keeps Claude Code, which reads `<pid>.json`, from taking it for a
//! session.
//!
//! An entry's `code`, `base`, `agent` and `sid` are optional: a reader that
//! does not know them matches on `name`, and an entry without them is
//! matched on `name` alone.
//!
//! The file names the marspot that wrote it.  A reader drops a table
//! whose writer is gone, and an entry whose session is gone, so a quit
//! or crashed marspot leaves no name pointing anywhere.
//!
//! A pane with a code has an `address` too: a socket the message
//! process listens on for as long as the pane is open, which hands
//! what arrives to whichever session the pane runs at that moment.
//! Senders that know the key send there; a reader without it uses
//! `socket`, the session's own inbox, as before.
//!
//! A pane whose agent has no inbox, because which session it runs is
//! not known yet, is in the table too, under `noInbox` and without a
//! socket.  It is there to be told apart from, not to be written to:
//! with it listed, the name two panes share stays a question for the
//! sender, and its own full name is answered with why nothing can be
//! sent.  A reader from before this key does not see these entries and
//! reads the rest as it always has.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::json::{self, Value, obj};
use crate::proc;
use crate::registry::{self, Entry};
use crate::resolve::Target;

pub use crate::pane_address::{address_for, is_address};

const PREFIX: &str = ".marspot-panes-";
/// The table's key for panes whose agent has no inbox.
const NO_INBOX: &str = "noInbox";

/// One pane that runs exactly one agent session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pane {
    /// The pane's name, as marspot draws it.
    pub name: String,
    /// The pid of the session's registry record; of the agent's own
    /// process for a pane without an inbox.
    pub pid: i32,
    /// The session's inbox socket; empty for a pane without one.
    pub socket: String,
    /// The pane's identity code and its directory's name; `base#code`
    /// is its full name.
    pub code: Option<u16>,
    pub base: Option<String>,
    /// The agent in it: `claude`, `codex`, `gemini` or `kimi`.
    pub agent: Option<String>,
    /// A shadow pane, which answers only to its full name.  Written
    /// only when set; a reader without the key matches it by base too.
    pub shadow: bool,
    /// `socket` is not the session's own inbox but one that takes its
    /// messages first (the host that runs it decides what goes on).
    /// Written only when set: a reader without the key finds no record
    /// with that socket and leaves the pane out, so a message never
    /// goes around it.
    pub routed: bool,
    /// The pane's own id in the marspot that wrote the table, never
    /// given to another pane: the code is, once this pane has closed.
    /// Written only when known.
    pub sid: Option<u64>,
    /// The pane's own address, served by the message process.
    pub address: Option<String>,
}

impl Pane {
    /// Whether anything can be sent to the session in this pane.
    pub fn has_inbox(&self) -> bool {
        !self.socket.is_empty()
    }

    /// Where a message for this pane goes: its address while the
    /// message process serves it, the session's inbox otherwise.  A
    /// killed message process leaves its socket file behind, so serving
    /// is judged by a connection being taken, not by the file.
    pub fn send_to(&self) -> &str {
        match &self.address {
            Some(a) if marspot_term::uds_path::connect(a).is_ok() => a,
            _ => &self.socket,
        }
    }

    /// Whether `path` reaches this pane: its session's inbox or its address.
    pub fn is_at(&self, path: &str) -> bool {
        (self.has_inbox() && self.socket == path) || self.address.as_deref() == Some(path)
    }

    /// What a sender is told who names a pane without an inbox.
    pub fn no_inbox_text(&self) -> String {
        format!(
            "{} has no inbox yet: marspot does not know for certain which {} session that pane runs, so nothing was sent. Try again later",
            self.target().full_name(),
            self.agent.as_deref().unwrap_or("agent")
        )
    }

    /// The pane as name resolution sees it.
    pub fn target(&self) -> Target<'_> {
        match (&self.base, self.code) {
            (Some(base), Some(_)) => Target { base, code: self.code, kind: self.agent.as_deref(), shadow: self.shadow },
            _ => Target { base: &self.name, code: None, kind: self.agent.as_deref(), shadow: self.shadow },
        }
    }

    /// `base#code`, when the name drawn on the pane is the base alone.
    pub fn full_name_if_not_shown(&self) -> Option<String> {
        let full = self.target().full_name();
        (full != self.name).then_some(full)
    }
}

/// The table one marspot writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Table {
    /// The writing marspot: its state root, pid and start time.
    pub owner: String,
    pub pid: i32,
    pub proc_start: String,
    pub panes: Vec<Pane>,
}

impl Table {
    fn to_json(&self) -> String {
        let row = |p: &Pane| {
            let mut v = obj([("name", Value::from(p.name.as_str())), ("pid", Value::from(i64::from(p.pid)))]);
            if p.has_inbox() {
                v.set("socket", Value::from(p.socket.as_str()));
            }
            if let Some(code) = p.code {
                v.set("code", Value::from(i64::from(code)));
            }
            if let Some(base) = &p.base {
                v.set("base", Value::from(base.as_str()));
            }
            if let Some(agent) = &p.agent {
                v.set("agent", Value::from(agent.as_str()));
            }
            if p.shadow {
                v.set("shadow", Value::from(true));
            }
            if p.routed {
                v.set("routed", Value::from(true));
            }
            if let Some(sid) = p.sid.and_then(|s| i64::try_from(s).ok()) {
                v.set("sid", Value::from(sid));
            }
            if let Some(a) = &p.address {
                v.set("address", Value::from(a.as_str()));
            }
            v
        };
        let (with, without): (Vec<&Pane>, Vec<&Pane>) = self.panes.iter().partition(|p| p.has_inbox());
        let mut v = obj([
            ("owner", Value::from(self.owner.as_str())),
            ("pid", Value::from(i64::from(self.pid))),
            ("procStart", Value::from(self.proc_start.as_str())),
            ("panes", Value::Arr(with.into_iter().map(row).collect())),
        ]);
        // its own key, and only when there is one: an earlier reader
        // takes every entry of `panes` for a session with a socket
        if !without.is_empty() {
            v.set(NO_INBOX, Value::Arr(without.into_iter().map(row).collect()));
        }
        v.to_json()
    }

    fn parse(text: &str) -> Option<Table> {
        let v = json::parse(text).ok()?;
        let read = |key: &str, with_socket: bool| -> Vec<Pane> {
            v.get(key)
                .map_or(&[][..], Value::arr)
                .iter()
                .filter_map(|p| {
                    Some(Pane {
                        name: p.str_at("name")?.to_string(),
                        pid: i32::try_from(p.get("pid")?.i64()?).ok()?,
                        socket: if with_socket { p.str_at("socket")?.to_string() } else { String::new() },
                        code: p.get("code").and_then(Value::i64).and_then(|c| u16::try_from(c).ok()),
                        base: p.str_at("base").map(str::to_string),
                        agent: p.str_at("agent").map(str::to_string),
                        shadow: p.get("shadow").and_then(Value::bool) == Some(true),
                        routed: p.get("routed").and_then(Value::bool) == Some(true),
                        sid: p.get("sid").and_then(Value::i64).and_then(|s| u64::try_from(s).ok()),
                        address: p.str_at("address").map(str::to_string),
                    })
                })
                .collect()
        };
        let mut panes = read("panes", true);
        panes.extend(read(NO_INBOX, false));
        Some(Table {
            owner: v.str_at("owner")?.to_string(),
            pid: i32::try_from(v.get("pid")?.i64()?).ok()?,
            proc_start: v.str_at("procStart")?.to_string(),
            panes,
        })
    }

    fn writer_alive(&self) -> bool {
        proc::lstart(self.pid).as_deref() == Some(self.proc_start.as_str())
    }
}

/// The file `owner` writes in `dir`.
pub fn path_for(dir: &Path, owner: &str) -> PathBuf {
    dir.join(format!("{PREFIX}{:016x}.json", crate::pane_address::owner_hash(owner)))
}

/// The table `owner` wrote, while its writer lives.
pub fn table_of(owner: &str) -> Option<Table> {
    registry::default_dirs()
        .iter()
        .filter_map(|d| fs::read_to_string(path_for(d, owner)).ok())
        .filter_map(|s| Table::parse(&s))
        .find(Table::writer_alive)
}

/// Write `table` atomically into every registry directory.
pub fn write(table: &Table) -> io::Result<()> {
    for dir in registry::default_dirs() {
        let path = path_for(&dir, &table.owner);
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, table.to_json())?;
        fs::rename(&tmp, &path)?;
    }
    Ok(())
}

/// Remove `owner`'s table.
pub fn remove(owner: &str) {
    for dir in registry::default_dirs() {
        let _ = fs::remove_file(path_for(&dir, owner));
    }
}

/// Every pane of every live marspot, each still naming a live session
/// in `entries`.
pub fn live(entries: &[Entry]) -> Vec<Pane> {
    let mut out: Vec<Pane> = Vec::new();
    for dir in registry::default_dirs() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for f in rd.flatten() {
            let name = f.file_name();
            let Some(name) = name.to_str() else { continue };
            if !(name.starts_with(PREFIX) && name.ends_with(".json")) {
                continue;
            }
            let Some(t) = fs::read_to_string(f.path()).ok().and_then(|s| Table::parse(&s)) else { continue };
            if !t.writer_alive() {
                continue;
            }
            for p in t.panes {
                // a pane without an inbox has no record to be found by:
                // it is there while its agent's process is
                let live = if p.routed {
                    entries.iter().any(|e| e.pid == p.pid) && Path::new(&p.socket).exists()
                } else if p.has_inbox() {
                    entries.iter().any(|e| e.pid == p.pid && e.socket.as_deref() == Some(p.socket.as_str()))
                } else {
                    proc::lstart(p.pid).is_some()
                };
                if live && !out.contains(&p) {
                    out.push(p);
                }
            }
        }
    }
    out
}

/// The pane a session sits in, by its record's pid.
pub fn of_pid(panes: &[Pane], pid: i32) -> Option<&Pane> {
    panes.iter().find(|p| p.pid == pid)
}

/// The pane session `pid` sits in, with an address, and the marspot
/// whose table lists it: what a hook needs to report to that marspot.
pub fn served(pid: i32) -> Option<(Pane, String)> {
    for dir in registry::default_dirs() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for f in rd.flatten() {
            let name = f.file_name();
            let Some(name) = name.to_str().filter(|n| n.starts_with(PREFIX) && n.ends_with(".json")) else { continue };
            let Some(t) = fs::read_to_string(dir.join(name)).ok().and_then(|s| Table::parse(&s)).filter(Table::writer_alive) else { continue };
            if let Some(p) = t.panes.into_iter().find(|p| p.pid == pid && p.address.is_some()) {
                return Some((p, t.owner));
            }
        }
    }
    None
}

/// The message process of the marspot `owner`: its record's directory.
pub fn mail_dir(owner: &str) -> PathBuf {
    match std::env::var_os("MARSPOT_TEST_MAIL_DIR") {
        Some(d) => PathBuf::from(d),
        None => Path::new(owner).join("peerbus").join("mail"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(name: &str, pid: i32) -> Pane {
        Pane { name: name.into(), pid, socket: format!("/tmp/cc-socks/{pid}.sock"), code: None, base: None, agent: None, shadow: false, routed: false, sid: None, address: None }
    }

    #[test]
    fn a_table_reads_back_and_names_its_writer() {
        let me = std::process::id() as i32;
        let coded = Pane { code: Some(3381), base: Some("spg".into()), agent: Some("codex".into()), sid: Some(41), ..pane("spg#3381", 7) };
        let t = Table { owner: "/tmp/owner".into(), pid: me, proc_start: proc::lstart(me).unwrap(), panes: vec![coded, pane("gds", 8), Pane { routed: true, ..pane("h.w", 9) }] };
        let back = Table::parse(&t.to_json()).unwrap();
        assert_eq!(back, t, "a routed pane keeps its mark");
        assert!(back.writer_alive());
        assert_eq!(back.panes[0].target(), Target { base: "spg", code: Some(3381), kind: Some("codex"), shadow: false });
        assert_eq!(back.panes[0].full_name_if_not_shown(), None);
        let lone = Pane { code: Some(3381), base: Some("spg".into()), ..pane("spg", 7) };
        assert_eq!(lone.full_name_if_not_shown().as_deref(), Some("spg#3381"));
        let gone = Table { proc_start: "Thu Jan  1 00:00:00 1970".into(), ..t };
        assert!(!gone.writer_alive(), "a recycled pid is not the writer");
    }

    /// A shadow pane keeps its mark through the table, so the hook and
    /// the MCP tools leave the plain name to the pane it helps.
    #[test]
    fn shadow_pane_name_survives_the_table() {
        let me = std::process::id() as i32;
        let parent = Pane { code: Some(1024), base: Some("spg".into()), ..pane("spg", 7) };
        let helper = Pane { code: Some(3381), base: Some("spg".into()), shadow: true, ..pane("spg#3381", 8) };
        let t = Table { owner: "/tmp/owner".into(), pid: me, proc_start: proc::lstart(me).unwrap(), panes: vec![parent, helper] };
        let back = Table::parse(&t.to_json()).unwrap();
        assert_eq!(back, t);
        let targets: Vec<Target> = back.panes.iter().map(Pane::target).collect();
        assert_eq!(crate::resolve::resolve("spg", &targets).map(|h| h.index), Ok(0));
        assert_eq!(crate::resolve::resolve("spg#3381", &targets).map(|h| h.index), Ok(1));
    }

    /// A table written before entries had a code is read, each entry
    /// matched on the name it was listed under.
    #[test]
    fn a_table_without_the_newer_fields_is_read() {
        let old = r#"{"owner":"/o","pid":1,"procStart":"x","panes":[{"name":"spg#2","pid":7,"socket":"/tmp/cc-socks/7.sock"}]}"#;
        let t = Table::parse(old).unwrap();
        assert_eq!(t.panes, vec![pane("spg#2", 7)]);
        assert_eq!(t.panes[0].target(), Target { base: "spg#2", code: None, kind: None, shadow: false });
        assert_eq!(of_pid(&t.panes, 7).map(|p| p.name.as_str()), Some("spg#2"));
    }

    /// The reader of the version before codes took `name`, `pid` and
    /// `socket` from each entry and nothing else; it accepts a table
    /// with the newer fields and finds the pane by the name drawn.
    #[test]
    fn a_reader_that_knows_three_fields_reads_the_newer_table() {
        let t = Table {
            owner: "/o".into(),
            pid: 1,
            proc_start: "x".into(),
            panes: vec![Pane { code: Some(3381), base: Some("spg".into()), agent: Some("claude".into()), ..pane("spg#3381", 7) }],
        };
        let v = json::parse(&t.to_json()).unwrap();
        let old_reader: Vec<(String, i32, String)> = v
            .get("panes")
            .map_or(&[][..], Value::arr)
            .iter()
            .filter_map(|p| Some((p.str_at("name")?.to_string(), i32::try_from(p.get("pid")?.i64()?).ok()?, p.str_at("socket")?.to_string())))
            .collect();
        assert_eq!(old_reader, vec![("spg#3381".to_string(), 7, "/tmp/cc-socks/7.sock".to_string())]);
        assert!(v.str_at("owner").is_some() && v.get("pid").is_some() && v.str_at("procStart").is_some());
    }

    fn waiting(name: &str, pid: i32) -> Pane {
        Pane { socket: String::new(), code: Some(7359), base: Some("proj".into()), agent: Some("codex".into()), ..pane(name, pid) }
    }

    #[test]
    fn a_pane_without_an_inbox_reads_back_as_one() {
        let bound = Pane { code: Some(1807), base: Some("proj".into()), agent: Some("codex".into()), ..pane("proj#1807", 7) };
        let t = Table { owner: "/o".into(), pid: 1, proc_start: "x".into(), panes: vec![bound.clone(), waiting("proj#7359", 8)] };
        let back = Table::parse(&t.to_json()).unwrap();
        assert_eq!(back, t);
        assert!(back.panes[0].has_inbox() && !back.panes[1].has_inbox());
        assert_eq!(
            back.panes[1].no_inbox_text(),
            "proj#7359 has no inbox yet: marspot does not know for certain which codex session that pane runs, so nothing was sent. Try again later"
        );
        // a table with no such pane is written as it always was
        let plain = Table { panes: vec![bound], ..t };
        assert!(!plain.to_json().contains(NO_INBOX));
    }

    /// The reader from before `noInbox`: every entry of `panes` with a
    /// name, a pid and a socket, and nothing else of the file.  It
    /// reads a table that lists a pane without an inbox exactly as it
    /// reads one that does not.
    #[test]
    fn a_reader_from_before_panes_without_inboxes_reads_the_same_table() {
        let bound = Pane { code: Some(1807), base: Some("proj".into()), agent: Some("codex".into()), ..pane("proj#1807", 7) };
        let old_reader = |t: &Table| -> Vec<(String, i32, String)> {
            let v = json::parse(&t.to_json()).unwrap();
            v.get("panes")
                .map_or(&[][..], Value::arr)
                .iter()
                .filter_map(|p| Some((p.str_at("name")?.to_string(), i32::try_from(p.get("pid")?.i64()?).ok()?, p.str_at("socket")?.to_string())))
                .collect()
        };
        let without = Table { owner: "/o".into(), pid: 1, proc_start: "x".into(), panes: vec![bound.clone()] };
        let with = Table { panes: vec![bound, waiting("proj#7359", 8)], ..without.clone() };
        assert_eq!(old_reader(&with), old_reader(&without));
        assert_eq!(old_reader(&with), vec![("proj#1807".to_string(), 7, "/tmp/cc-socks/7.sock".to_string())]);
    }

    /// The address goes through the table; the reader from before it
    /// reads the same three fields it always did.
    #[test]
    fn a_pane_address_survives_the_table_and_old_readers_skip_it() {
        let addr = address_for(Path::new("/tmp/cc-socks"), "/o", 4751);
        let a = addr.to_str().unwrap().to_string();
        assert!(is_address(&a), "{a}");
        assert!(!is_address("/tmp/cc-socks/4751.sock") && !is_address("mp-abcdef-1.sock"));
        assert_ne!(addr, address_for(Path::new("/tmp/cc-socks"), "/p", 4751), "owners do not share addresses");
        let coded = Pane { code: Some(4751), base: Some("q".into()), address: Some(a.clone()), ..pane("q", 7) };
        let t = Table { owner: "/o".into(), pid: 1, proc_start: "x".into(), panes: vec![coded.clone()] };
        let back = Table::parse(&t.to_json()).unwrap();
        assert_eq!(back.panes, vec![coded.clone()]);
        let v = json::parse(&t.to_json()).unwrap();
        let p = &v.get("panes").unwrap().arr()[0];
        assert_eq!((p.str_at("name"), p.str_at("socket")), (Some("q"), Some("/tmp/cc-socks/7.sock")));
        assert!(coded.is_at(&a) && coded.is_at("/tmp/cc-socks/7.sock") && !coded.is_at("/tmp/cc-socks/8.sock"));
        assert_eq!(coded.send_to(), "/tmp/cc-socks/7.sock", "an address nobody serves is not sent to");
    }

    /// The socket file a killed message process left behind is not an
    /// address anybody serves.
    #[test]
    fn a_stale_address_file_is_not_sent_to() {
        let dir = PathBuf::from(format!("/tmp/mpa-{}", crate::rand::hex(6)));
        fs::create_dir_all(&dir).unwrap();
        let addr = address_for(&dir, "/o", 12);
        let listener = std::os::unix::net::UnixListener::bind(&addr).unwrap();
        let p = Pane { code: Some(12), address: Some(addr.to_str().unwrap().into()), ..pane("q", 7) };
        assert_eq!(p.send_to(), addr.to_str().unwrap(), "served: sent to the address");
        drop(listener);
        assert!(addr.exists(), "the file stays, as after a kill");
        assert_eq!(p.send_to(), "/tmp/cc-socks/7.sock");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn file_names_are_per_owner_and_hidden() {
        let a = path_for(Path::new("/r"), "/x/a");
        assert_ne!(a, path_for(Path::new("/r"), "/x/b"));
        let n = a.file_name().unwrap().to_str().unwrap();
        assert!(n.starts_with('.') && n.parse::<i32>().is_err());
    }
}
