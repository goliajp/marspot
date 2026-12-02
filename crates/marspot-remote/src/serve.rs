//! One device's connection after its handshake: read-only access to the
//! panes and to conversations, as wire messages over the encrypted
//! channel.
//!
//! The reader thread takes the device's requests.  Each subscription is
//! a thread of its own on a control socket connection of its own,
//! asleep until the shell writes a change; it writes to the device
//! through the shared sending half.  When the device leaves, every
//! control connection is shut, which ends those threads and the shell's
//! subscriptions with them: with no device connected nothing is
//! subscribed.

use std::collections::HashMap;
use std::io;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use marspot_json::Value;
use marspot_remote_proto::{self as proto, Coll, Cursor, Msg, refusal};

use crate::ctl::{Ctl, big, obj};
use crate::link::{BULK, CONTROL, In, Incoming, Out};
use crate::rows::{self, Panes};

/// Conversations one device follows at once: the one in front and
/// three behind it.
pub const CONVO_SUBS: usize = 4;

pub struct Device {
    pub control: PathBuf,
    pub epoch: u64,
    pub name: String,
}

type Shared = Arc<Mutex<Out>>;

/// Send `m` on `stream`, a record per wire frame.
pub fn send(out: &Shared, stream: usize, m: &Msg) -> io::Result<()> {
    let mut buf = Vec::new();
    proto::encode(m, &mut buf);
    let mut o = out.lock().unwrap_or_else(|p| p.into_inner());
    let mut rest = &buf[..];
    while let Ok(Some((_, _, used))) = proto::wire::get_frame(rest) {
        o.send(stream, &rest[..used])?;
        rest = &rest[used..];
    }
    Ok(())
}

fn refuse(out: &Shared, req: u64, code: u64, text: &str) {
    let _ = send(out, CONTROL, &Msg::Refused { req, code, text: text.into() });
}

/// Serve the device until it leaves.
pub fn run(dev: &Device, mut inp: In, out: Out) {
    let out: Shared = Arc::new(Mutex::new(out));
    let mut subs: HashMap<String, UnixStream> = HashMap::new();
    let mut said_hello = false;
    loop {
        let bytes = match inp.recv() {
            Ok(Incoming::Record(_, b)) => b,
            Ok(Incoming::Ping(p)) => {
                let _ = out.lock().unwrap_or_else(|p| p.into_inner()).pong(&p);
                continue;
            }
            Ok(Incoming::Closed) => break,
            Err(e) => {
                eprintln!("device {}: {e}", dev.name);
                break;
            }
        };
        let Ok(Some((m, _))) = proto::decode(&bytes) else { break };
        if !said_hello {
            match m {
                Msg::Hello { min_compat, current } if proto::negotiate((proto::MIN_COMPAT, proto::CURRENT), (min_compat, current)).is_some() => {
                    said_hello = true;
                    let _ = send(&out, CONTROL, &Msg::Hello { min_compat: proto::MIN_COMPAT, current: proto::CURRENT });
                    continue;
                }
                _ => {
                    refuse(&out, 0, refusal::VERSION, "say hello with a version this side speaks");
                    break;
                }
            }
        }
        handle(dev, &out, &mut subs, m);
    }
    for s in subs.values() {
        let _ = s.shutdown(std::net::Shutdown::Both);
    }
    out.lock().unwrap_or_else(|p| p.into_inner()).close();
}

fn handle(dev: &Device, out: &Shared, subs: &mut HashMap<String, UnixStream>, m: Msg) {
    match m {
        Msg::Subscribe { coll: Coll::Panes, cursor, .. } if !subs.contains_key("") => start(dev, out, subs, String::new(), move |d, o, c| panes(d, o, c, cursor)),
        Msg::Subscribe { coll: Coll::Convo, session, cursor } if !subs.contains_key(&session) => {
            if subs.keys().filter(|k| !k.is_empty()).count() >= CONVO_SUBS {
                return refuse(out, 0, refusal::TOO_MANY, "four conversations are followed already");
            }
            let s = session.clone();
            start(dev, out, subs, session, move |d, o, c| convo(d, o, c, &s, cursor));
        }
        Msg::Unsubscribe { coll, session } => {
            let key = if coll == Coll::Panes { String::new() } else { session };
            if let Some(s) = subs.remove(&key) {
                let _ = s.shutdown(std::net::Shutdown::Both);
            }
        }
        Msg::ConvoRead { req, session, before, limit, expand } => {
            let (control, o) = (dev.control.clone(), Arc::clone(out));
            let spawned = std::thread::Builder::new().name("remote-read".into()).spawn(move || {
                if let Err(e) = page(&control, &o, req, &session, before, limit, expand) {
                    refuse(&o, req, refusal::BAD_REQUEST, &e.to_string());
                }
            });
            if spawned.is_err() {
                refuse(out, req, refusal::TOO_MANY, "no thread for the read");
            }
        }
        _ => {}
    }
}

/// Open a control connection for subscription `key` and follow it on a
/// thread of its own.
fn start(dev: &Device, out: &Shared, subs: &mut HashMap<String, UnixStream>, key: String, follow: impl FnOnce(&Device, &Shared, Ctl) -> io::Result<()> + Send + 'static) {
    let ctl = match Ctl::open(&dev.control) {
        Ok(c) => c,
        Err(e) => return refuse(out, 0, refusal::BAD_REQUEST, &format!("the shell is not reachable: {e}")),
    };
    let Ok(closer) = ctl.closer() else { return };
    let d = Device { control: dev.control.clone(), epoch: dev.epoch, name: dev.name.clone() };
    let o = Arc::clone(out);
    let spawned = std::thread::Builder::new().name("remote-sub".into()).spawn(move || {
        if let Err(e) = follow(&d, &o, ctl) {
            eprintln!("device {}: a subscription ended: {e}", d.name);
        }
    });
    if spawned.is_ok() {
        subs.insert(key, closer);
    }
}

fn refused(r: crate::ctl::Refused) -> io::Error {
    io::Error::other(format!("{}: {}", r.error, r.message))
}

fn panes(dev: &Device, out: &Shared, mut ctl: Ctl, cursor: Option<Cursor>) -> io::Result<()> {
    let first = ctl.request("events.subscribe", obj(vec![]))?.map_err(refused)?;
    let mut table = Panes::new(dev.epoch);
    table.update(first.get("panes").unwrap_or(&Value::Null));
    match cursor.and_then(|c| table.since(c)) {
        Some((rows, gone)) => send(out, CONTROL, &Msg::PanesDelta { cursor: table.cursor(), rows, gone })?,
        None => send(out, CONTROL, &Msg::PanesSnapshot { cursor: table.cursor(), rows: table.rows().to_vec() })?,
    }
    while let Some(ev) = ctl.line()? {
        let (rows, gone) = table.update(ev.get("panes").unwrap_or(&Value::Null));
        if !rows.is_empty() || !gone.is_empty() {
            send(out, CONTROL, &Msg::PanesDelta { cursor: table.cursor(), rows, gone })?;
        }
    }
    Ok(())
}

/// The pane holding `session` now, by a look at the pane list.
fn pane_of(control: &std::path::Path, session: &str) -> io::Result<Option<u64>> {
    let mut ctl = Ctl::open(control)?;
    let list = ctl.request("events.subscribe", obj(vec![]))?.map_err(refused)?;
    let found = list.get("panes").map(Value::arr).unwrap_or(&[]).iter().find(|r| r.str_at("session") == Some(session) && !session.is_empty());
    Ok(found.and_then(|r| r.get("id")?.i64()).map(|i| i as u64))
}

fn convo(dev: &Device, out: &Shared, mut ctl: Ctl, session: &str, cursor: Option<Cursor>) -> io::Result<()> {
    let Some(pane) = pane_of(&dev.control, session)? else {
        refuse(out, 0, refusal::UNKNOWN_SESSION, "no pane holds that session");
        return Ok(());
    };
    let mut args = vec![("target", Value::from(pane.to_string()))];
    if let Some(c) = cursor {
        args.push(("epoch", c.epoch.to_string().into()));
        args.push(("rev", c.rev.to_string().into()));
    }
    let mut v = ctl.request("convo.subscribe", obj(args))?.map_err(refused)?;
    loop {
        if v.str_at("session") != Some(session) {
            refuse(out, 0, refusal::UNKNOWN_SESSION, "the pane moved to another session");
            return Ok(());
        }
        let cursor = Cursor { epoch: big(&v, "epoch"), rev: big(&v, "rev") };
        let msgs = rows::convo_msgs(&v);
        let m = if v.get("snapshot").and_then(Value::bool) == Some(true) {
            Msg::ConvoSnapshot { session: session.into(), cursor, msgs, older: v.get("older").and_then(Value::bool) == Some(true) }
        } else {
            Msg::ConvoDelta { session: session.into(), cursor: Some(cursor), msgs }
        };
        send(out, CONTROL, &m)?;
        match ctl.line()? {
            Some(next) => v = next,
            None => return Ok(()),
        }
    }
}

fn page(control: &std::path::Path, out: &Shared, req: u64, session: &str, before: Option<u64>, limit: u32, expand: Option<u64>) -> io::Result<()> {
    let pane = pane_of(control, session)?.ok_or_else(|| io::Error::other("no pane holds that session"))?;
    let mut args = vec![("target", Value::from(pane.to_string())), ("limit", i64::from(limit.max(1)).into())];
    if let Some(b) = before {
        args.push(("before", b.to_string().into()));
    }
    if let Some(e) = expand {
        args.push(("expand", e.to_string().into()));
    }
    let v = Ctl::open(control)?.request("convo.read", obj(args))?.map_err(refused)?;
    let expanded = v.get("expanded").and_then(Value::bool) == Some(true);
    let older = v.get("older").and_then(Value::bool) == Some(true);
    send(out, BULK, &Msg::ConvoPage { req, session: session.into(), msgs: rows::convo_msgs(&v), older, expanded })
}
