//! The usage readings of one agent's accounts, as one file.
//!
//! Format, version 1 (`usage/<agent>.json`):
//!
//! ```text
//! {"v":1,"agent":"claude","read_at":1795000000,"accounts":[
//!   {"profile":3,"label":"P3","open":true,"read_at":1795000000,
//!    "windows":[{"name":"week","used":0.42,"resets_at":1795400000},
//!               {"name":"model:fable","used":0.30,"resets_at":1795400000}]}]}
//! ```
//!
//! `used` is the share of the window used, 0 to 1.  Window names:
//! `week`, `five_hour`, and `model:<label>` for a model's own window.
//! An account's `read_at` defaults to the file's.  `refused_at`, only
//! on an account whose login was refused once and not settled since, is
//! when that was, and `missed_at`, only on one whose login the last look
//! did not find stored, when that was first so; a reader that does not
//! know them loses nothing.  An entry that does not read (a field
//! missing or of the wrong type, a share outside 0 to 10) is left out on
//! its own; a file that does not read at all is as if there were none; a
//! `v` above `V.1` is `Error::Version`.  Only the process holding
//! `usage/poll.lock` writes it.

use std::io::{self, Write as _};

use marspot_json::{Value, obj};

use crate::{Agent, Dir, Error};

pub const V: (u32, u32) = (1, 1);

/// A reading older than this is stale, and its account is not picked.
pub const STALE_S: i64 = 15 * 60;

const MAX_BYTES: u64 = 1024 * 1024;
const MAX_ACCOUNTS: usize = 256;
const MAX_WINDOWS: usize = 32;

#[derive(Clone, Debug, PartialEq)]
pub struct WindowReading {
    pub name: String,
    pub used: f64,
    pub resets_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AccountUsage {
    pub profile: u8,
    pub label: String,
    /// It answers now (no refusal, no login problem).
    pub open: bool,
    pub read_at: i64,
    pub windows: Vec<WindowReading>,
    /// When its login was refused, while one refusal is all there is.
    pub refused_at: Option<i64>,
    /// When its login was first not found stored, while one look is all
    /// there is.
    pub missed_at: Option<i64>,
}

impl AccountUsage {
    pub fn window(&self, name: &str) -> Option<&WindowReading> {
        self.windows.iter().find(|w| w.name == name)
    }

    pub fn stale(&self, now: i64) -> bool {
        now - self.read_at > STALE_S
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Readings {
    pub agent: Agent,
    pub read_at: i64,
    pub accounts: Vec<AccountUsage>,
}

fn num(v: &Value, key: &str) -> Option<f64> {
    match v.get(key)? {
        Value::Num(n) if n.is_finite() => Some(*n),
        _ => None,
    }
}

fn int(v: &Value, key: &str, hi: f64) -> Option<i64> {
    num(v, key).filter(|n| n.fract() == 0.0 && *n >= 0.0 && *n <= hi).map(|n| n as i64)
}

impl Readings {
    pub fn to_json(&self) -> String {
        let accounts = self.accounts.iter().map(|a| {
            let windows = a.windows.iter().map(|w| {
                let mut o = obj([("name", Value::from(w.name.as_str())), ("used", Value::Num(w.used))]);
                if let Some(r) = w.resets_at {
                    o.set("resets_at", Value::from(r));
                }
                o
            });
            let mut o = obj([
                ("profile", Value::from(i64::from(a.profile))),
                ("label", Value::from(a.label.as_str())),
                ("open", Value::from(a.open)),
                ("read_at", Value::from(a.read_at)),
                ("windows", Value::Arr(windows.collect())),
            ]);
            if let Some(at) = a.refused_at {
                o.set("refused_at", Value::from(at));
            }
            if let Some(at) = a.missed_at {
                o.set("missed_at", Value::from(at));
            }
            o
        });
        obj([
            ("v", Value::from(i64::from(V.1))),
            ("agent", Value::from(self.agent.word())),
            ("read_at", Value::from(self.read_at)),
            ("accounts", Value::Arr(accounts.collect())),
        ])
        .to_json()
    }
}

/// Read a readings file's text; `Ok(None)` when it does not read.
pub fn parse(text: &str) -> Result<Option<Readings>, Error> {
    let Ok(v) = marspot_json::parse(text) else { return Ok(None) };
    let Some(ver) = int(&v, "v", f64::from(u32::MAX)) else { return Ok(None) };
    if ver > i64::from(V.1) {
        return Err(Error::Version { what: "usage readings format", ours: V, theirs: ver as u32 });
    }
    let (Some(agent), Some(read_at)) = (v.str_at("agent").and_then(Agent::from_word), int(&v, "read_at", 9e15)) else { return Ok(None) };
    let accounts = v.get("accounts").map_or(&[][..], Value::arr).iter().filter_map(|a| account(a, read_at)).take(MAX_ACCOUNTS).collect();
    Ok(Some(Readings { agent, read_at, accounts }))
}

fn account(a: &Value, file_read_at: i64) -> Option<AccountUsage> {
    let windows = a.get("windows")?.arr().iter().filter_map(window).take(MAX_WINDOWS).collect();
    Some(AccountUsage {
        profile: int(a, "profile", 255.0)? as u8,
        label: a.str_at("label")?.chars().take(64).collect(),
        open: a.get("open").and_then(Value::bool).unwrap_or(true),
        read_at: match a.get("read_at") {
            None => file_read_at,
            Some(_) => int(a, "read_at", 9e15)?,
        },
        windows,
        refused_at: int(a, "refused_at", 9e15),
        missed_at: int(a, "missed_at", 9e15),
    })
}

fn window(w: &Value) -> Option<WindowReading> {
    Some(WindowReading {
        name: w.str_at("name")?.chars().take(64).collect(),
        used: num(w, "used").filter(|u| (0.0..=10.0).contains(u))?,
        resets_at: match w.get("resets_at") {
            None | Some(Value::Null) => None,
            Some(_) => Some(int(w, "resets_at", 9e15)?),
        },
    })
}

/// The readings of `agent`'s accounts; `Ok(None)` when there are none
/// or the file does not read.
pub fn read(dir: &Dir, agent: Agent) -> Result<Option<Readings>, Error> {
    let path = dir.usage(agent);
    match std::fs::metadata(&path) {
        Ok(m) if m.len() <= MAX_BYTES => {}
        Ok(_) => return Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    match std::fs::read_to_string(&path) {
        Ok(t) => parse(&t).map(|r| r.filter(|r| r.agent == agent)),
        Err(e) if e.kind() == io::ErrorKind::InvalidData => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Replace the readings file: written to a temporary name and renamed.
pub fn write(dir: &Dir, r: &Readings) -> io::Result<()> {
    let path = dir.usage(r.agent);
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let mut f = crate::dir::file_options().write(true).create(true).truncate(true).open(&tmp)?;
    crate::dir::tighten_file(&f)?;
    f.write_all(r.to_json().as_bytes())?;
    drop(f);
    std::fs::rename(&tmp, &path)
}

#[cfg(test)]
#[path = "usage_tests.rs"]
mod tests;
