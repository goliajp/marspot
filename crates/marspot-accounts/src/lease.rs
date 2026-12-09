//! A lease: one placement of a session on an account, as a file.
//!
//! Format, version 1: one JSON object.
//!
//! ```text
//! {"v":1,"agent":"claude","profile":3,"class":"restricted","model":"fable-5-2",
//!  "rate":0.0067,"pid":4242,"procStart":"Tue Dec  1 09:00:00 2026",
//!  "holder":"embed:my-host","session":17,"at":1795000000,"until":1795000900}
//! ```
//!
//! `model`, `until` and `hours` may be absent.  `until`, where given, is
//! when the lease stops counting even though its holder lives: the app
//! writes it for a placement its own readings will hold by then.
//! `hours`, where given, is how long the work is expected to run, for
//! work of a known length (a batch command): it uses `rate` for that
//! long, not for as long as its holder lives.  Fields this
//! build does not know are skipped; a `v` above `V.1` is refused
//! (`Error::Version`), never guessed at.  A file that does not read as
//! a lease (not JSON, a field missing or of the wrong type, over
//! `MAX_BYTES`) holds nothing, and the next holder of the pick lock
//! removes it.

use std::io::{self, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use marspot_json::{Value, obj};

use crate::{Agent, Dir, Error, ModelClass, live};

/// The lease format versions this build reads, oldest to newest.
pub const V: (u32, u32) = (1, 1);

/// A lease file larger than this is not one.
const MAX_BYTES: u64 = 16 * 1024;

/// Lease files read at most per listing; past it the rest are not
/// counted.  Far above what the session caps allow on one machine.
const MAX_LEASES: usize = 4096;

/// Who holds a lease.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Holder {
    /// The marspot app.
    App,
    /// A host linking the embedded library, by its name.
    Embed(String),
}

impl Holder {
    pub fn word(&self) -> String {
        match self {
            Holder::App => "app".into(),
            Holder::Embed(h) => format!("embed:{h}"),
        }
    }

    pub fn from_word(w: &str) -> Option<Holder> {
        match w {
            "app" => Some(Holder::App),
            _ => w.strip_prefix("embed:").filter(|h| !h.is_empty()).map(|h| Holder::Embed(h.into())),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lease {
    pub agent: Agent,
    pub profile: u8,
    pub class: ModelClass,
    pub model: Option<String>,
    /// What it is expected to use, weeks of the account an hour.
    pub rate: f64,
    /// The process the lease lives with, and its start time.
    pub pid: i32,
    pub proc_start: String,
    pub holder: Holder,
    pub session: u64,
    pub at: i64,
    pub until: Option<i64>,
    /// How long the work is expected to run, hours, where its length is
    /// known; `None` for a session that runs until it is ended.
    pub hours: Option<f64>,
    /// Its file name in `leases/`; empty until written or read.
    pub name: String,
}

/// What one file in `leases/` reads as.
#[derive(Clone, Debug, PartialEq)]
pub enum Parsed {
    Lease(Lease),
    /// Written by a newer format than this build reads.
    Newer(u32),
    /// Not a lease.
    Corrupt,
}

fn class_word(c: ModelClass) -> &'static str {
    match c {
        ModelClass::Restricted => "restricted",
        ModelClass::Plain => "plain",
    }
}

fn num(v: &Value, key: &str) -> Option<f64> {
    match v.get(key)? {
        Value::Num(n) if n.is_finite() => Some(*n),
        _ => None,
    }
}

impl Lease {
    pub fn to_json(&self) -> String {
        let mut v = obj([
            ("v", Value::from(i64::from(V.1))),
            ("agent", Value::from(self.agent.word())),
            ("profile", Value::from(i64::from(self.profile))),
            ("class", Value::from(class_word(self.class))),
            ("rate", Value::Num(self.rate)),
            ("pid", Value::from(i64::from(self.pid))),
            ("procStart", Value::from(self.proc_start.as_str())),
            ("holder", Value::from(self.holder.word())),
            ("session", Value::Num(self.session as f64)),
            ("at", Value::from(self.at)),
        ]);
        if let Some(m) = &self.model {
            v.set("model", Value::from(m.as_str()));
        }
        if let Some(u) = self.until {
            v.set("until", Value::from(u));
        }
        if let Some(h) = self.hours {
            v.set("hours", Value::Num(h));
        }
        v.to_json()
    }

    /// What it is expected to use within the next `h` hours, weeks of
    /// the account.
    pub fn use_within(&self, h: f64) -> f64 {
        self.rate * self.hours.map_or(h, |own| own.min(h))
    }

    /// Whether it still counts at `now`: its holder is the process that
    /// wrote it and its `until` has not passed.
    pub fn counts(&self, now: i64) -> bool {
        self.until.is_none_or(|u| now < u) && live::same(self.pid, &self.proc_start)
    }
}

/// Read one lease file's text.
pub fn parse(text: &str) -> Parsed {
    let Ok(v) = marspot_json::parse(text) else { return Parsed::Corrupt };
    let Some(ver) = num(&v, "v").filter(|n| n.fract() == 0.0 && *n >= 0.0 && *n <= f64::from(u32::MAX)) else { return Parsed::Corrupt };
    let ver = ver as u32;
    if ver > V.1 {
        return Parsed::Newer(ver);
    }
    if ver < V.0 {
        return Parsed::Corrupt;
    }
    fields(&v).map_or(Parsed::Corrupt, Parsed::Lease)
}

fn fields(v: &Value) -> Option<Lease> {
    let int = |k: &str, lo: f64, hi: f64| num(v, k).filter(|n| n.fract() == 0.0 && *n >= lo && *n <= hi);
    let class = match v.str_at("class")? {
        "restricted" => ModelClass::Restricted,
        "plain" => ModelClass::Plain,
        _ => return None,
    };
    let model = match v.get("model") {
        None | Some(Value::Null) => None,
        Some(m) => Some(m.str()?.to_string()),
    };
    let until = match v.get("until") {
        None | Some(Value::Null) => None,
        Some(_) => Some(int("until", 0.0, 9e15)? as i64),
    };
    let hours = match v.get("hours") {
        None | Some(Value::Null) => None,
        Some(_) => Some(num(v, "hours").filter(|h| *h >= 0.0)?),
    };
    Some(Lease {
        agent: Agent::from_word(v.str_at("agent")?)?,
        profile: int("profile", 0.0, 255.0)? as u8,
        class,
        model,
        rate: num(v, "rate").filter(|r| *r >= 0.0)?,
        pid: int("pid", 2.0, f64::from(i32::MAX))? as i32,
        proc_start: v.str_at("procStart")?.to_string(),
        holder: Holder::from_word(v.str_at("holder")?)?,
        session: int("session", 0.0, 9e15)? as u64,
        at: int("at", 0.0, 9e15)? as i64,
        until,
        hours,
        name: String::new(),
    })
}

static SEQ: AtomicU64 = AtomicU64::new(0);

fn file_name(l: &Lease) -> String {
    let who: String = l.holder.word().chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '.' }).collect();
    format!("{who}-{}-{}-{}.lease", l.pid, l.at, SEQ.fetch_add(1, Ordering::Relaxed))
}

/// Write `lease` under a new name: a temporary file opened with
/// `O_EXCL`, renamed into place, so a reader sees all of it or nothing.
/// Returns it with its name.
pub fn write(dir: &Dir, mut lease: Lease) -> io::Result<Lease> {
    lease.name = file_name(&lease);
    let tmp = dir.leases().join(format!(".{}.tmp", lease.name));
    let mut f = crate::dir::file_options().write(true).create_new(true).open(&tmp)?;
    f.write_all(lease.to_json().as_bytes())?;
    drop(f);
    std::fs::rename(&tmp, dir.leases().join(&lease.name))?;
    Ok(lease)
}

/// Remove the lease `name`; one already gone is not an error.
pub fn remove(dir: &Dir, name: &str) -> io::Result<()> {
    match std::fs::remove_file(dir.leases().join(name)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Every `*.lease` in the directory, as read.
pub fn read_all(dir: &Dir) -> io::Result<Vec<(String, Parsed)>> {
    let mut out = Vec::new();
    let entries = match std::fs::read_dir(dir.leases()) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
        r => r?,
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".lease") || name.starts_with('.') {
            continue;
        }
        if out.len() >= MAX_LEASES {
            break;
        }
        out.push((name, read_one(&e.path())));
    }
    marspot_sort::by(&mut out, |a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn read_one(path: &Path) -> Parsed {
    match std::fs::metadata(path) {
        Ok(m) if m.len() <= MAX_BYTES => {}
        _ => return Parsed::Corrupt,
    }
    std::fs::read_to_string(path).map_or(Parsed::Corrupt, |t| parse(&t))
}

/// The leases that count at `now`, read without the lock and without
/// removing anything; a newer format is an error.
pub fn live(dir: &Dir, now: i64) -> Result<Vec<Lease>, Error> {
    let mut out = Vec::new();
    for (name, p) in read_all(dir)? {
        match p {
            Parsed::Lease(l) if l.counts(now) => out.push(Lease { name, ..l }),
            Parsed::Newer(v) => return Err(Error::Version { what: "lease format", ours: V, theirs: v }),
            _ => {}
        }
    }
    Ok(out)
}

/// `live`, for the holder of the pick lock: what does not count (its
/// holder gone, its `until` past, not a lease) is removed on the way,
/// and so is a temporary file left over from a write that did not
/// finish.  A file that cannot be removed counts for nothing all the
/// same: it is told (`set_warn`) and the sweep goes on.
pub fn sweep(dir: &Dir, now: i64, _held: &crate::FileLock) -> Result<Vec<Lease>, Error> {
    let mut out = Vec::new();
    let mut newer = None;
    for (name, p) in read_all(dir)? {
        match p {
            Parsed::Lease(l) if l.counts(now) => out.push(Lease { name, ..l }),
            Parsed::Newer(v) => newer = Some(v),
            _ => {
                if let Err(e) = remove(dir, &name) {
                    crate::warn::warn("lease_not_removed", &format!("{name}: {e}"));
                }
            }
        }
    }
    remove_left_temps(dir);
    match newer {
        Some(v) => Err(Error::Version { what: "lease format", ours: V, theirs: v }),
        None => Ok(out),
    }
}

#[path = "lease_temps.rs"]
mod temps;
use temps::remove_left_temps;
#[cfg(test)]
use temps::TEMP_LEFT;

#[cfg(test)]
#[path = "lease_tests.rs"]
pub(crate) mod tests;
