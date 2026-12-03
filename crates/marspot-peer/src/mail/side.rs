//! The requests the message process answers beside its record: the
//! inboxes it keeps for the shell (`relays`) and the pane addresses it
//! listens on (`post`).  They are answered on the connection's own
//! thread, so starting a relay never holds up the record's writer.
//!
//! ```text
//! {"op":"relay_open","agent_pid":N,"agent_start":N,"tag":…,"public_dir":…,"upstream":…[,"acks":true]}
//! {"op":"relay_close","id":…}
//! {"op":"relays"}
//! {"op":"panes","owner":…,"open":[code,…]}
//! ```

use std::path::PathBuf;
use std::sync::Arc;

use marspot_proc::ProcId;

use crate::json::Value;

use super::control::{err, ok};
use super::post::Post;
use super::relays::{Open, Relays};

const MAX_PATH: usize = 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum SideReq {
    RelayOpen(Open),
    RelayClose { id: String },
    Relays,
    /// `silent`: the installed marspot-peer's hooks report no turns.
    Panes { owner: String, open: Vec<u16>, silent: bool },
}

pub struct Side {
    pub relays: Relays,
    pub post: Arc<Post>,
}

fn path(v: &Value, key: &str) -> Result<PathBuf, String> {
    let s = v.str_at(key).ok_or_else(|| format!("no `{key}`"))?;
    if !s.starts_with('/') || s.len() > MAX_PATH || s.contains(['\n', '\0']) {
        return Err(format!("`{key}` is not an absolute path"));
    }
    Ok(PathBuf::from(s))
}

fn num(v: &Value, key: &str) -> Result<i64, String> {
    v.get(key).and_then(Value::i64).filter(|n| *n > 0).ok_or_else(|| format!("no `{key}`"))
}

pub fn parse(op: &str, v: &Value) -> Result<SideReq, String> {
    Ok(match op {
        "relay_open" => {
            let pid = i32::try_from(num(v, "agent_pid")?).map_err(|_| "`agent_pid` is not a pid")?;
            let tag = v.str_at("tag").unwrap_or_default();
            if tag.len() > 256 || tag.contains('\n') {
                return Err("`tag` is not a name".into());
            }
            SideReq::RelayOpen(Open {
                agent: ProcId { pid, start_us: num(v, "agent_start")? as u64 },
                tag: tag.to_string(),
                public_dir: path(v, "public_dir")?,
                upstream: path(v, "upstream")?,
                acks: v.get("acks").and_then(Value::bool) == Some(true),
            })
        }
        "relay_close" => {
            let id = v.str_at("id").filter(|s| s.len() == 8 && s.bytes().all(|b| b.is_ascii_hexdigit())).ok_or("no `id`")?;
            SideReq::RelayClose { id: id.to_string() }
        }
        "relays" => SideReq::Relays,
        "panes" => {
            let owner = v.str_at("owner").filter(|o| !o.is_empty() && o.len() <= MAX_PATH).ok_or("no `owner`")?;
            let codes = v.get("open").map_or(&[][..], Value::arr);
            if codes.len() > 4096 {
                return Err("too many panes".into());
            }
            let open = codes.iter().map(|c| c.i64().and_then(|c| u16::try_from(c).ok()).ok_or("an entry of `open` is not a code")).collect::<Result<_, _>>()?;
            SideReq::Panes { owner: owner.to_string(), open, silent: v.get("silent_hooks").and_then(Value::bool) == Some(true) }
        }
        other => return Err(format!("unknown op {other:?}")),
    })
}

impl Side {
    pub fn answer(&self, req: SideReq) -> String {
        match req {
            SideReq::RelayOpen(o) => match self.relays.open(o) {
                Ok((row, adopted)) => ok(vec![
                    ("id", row.id.as_str().into()),
                    ("public", row.public.to_string_lossy().as_ref().into()),
                    ("send", row.send.to_string_lossy().as_ref().into()),
                    ("relay_pid", i64::from(row.relay.pid).into()),
                    ("adopted", adopted.into()),
                ]),
                Err(e) => err(&e),
            },
            SideReq::RelayClose { id } => match self.relays.close(&id) {
                true => ok(vec![]),
                false => err("no such relay"),
            },
            SideReq::Relays => ok(vec![("relays", Value::Arr(self.relays.list())), ("panes", self.post.status())]),
            SideReq::Panes { owner, open, silent } => {
                self.post.panes(&owner, open, silent);
                ok(vec![("panes", self.post.status())])
            }
        }
    }
}
