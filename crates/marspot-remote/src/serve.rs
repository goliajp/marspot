//! One device's connection after its handshake: read-only access to the
//! panes and to conversations, as wire messages over the encrypted
//! channel.
//!
//! The reader thread takes the device's requests and keeps the device
//! honest: a device that sends nothing for a heartbeat is pinged, and
//! one that answers nothing for another is dropped.  Subscriptions
//! (`subs`) write to the device through the shared sending half; a
//! write the device does not read in time drops the device, so no
//! thread waits on it for long.  When the device leaves, every control
//! connection is shut, which ends the shell's subscriptions with them:
//! with no device connected nothing is subscribed.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use marspot_json::Value;
use marspot_remote_proto::{self as proto, Coll, Msg, refusal};

use crate::READS_PER_DEVICE;
use crate::ctl::{Ctl, Refused, obj};
use crate::link::{BULK, CONTROL, In, Incoming, Out};
use crate::rows;
use crate::subs::{Subs, What};

/// Conversations one device follows at once: the one in front and
/// three behind it.
pub const CONVO_SUBS: usize = 4;

#[derive(Clone)]
pub struct Device {
    pub control: PathBuf,
    pub epoch: u64,
    pub name: String,
    /// How long the device may be silent before it is pinged.
    pub heartbeat: Duration,
    /// How long the shell may take to answer a request.
    pub answer_within: Duration,
}

pub(crate) type Shared = Arc<Mutex<Out>>;

fn out_of(out: &Shared) -> std::sync::MutexGuard<'_, Out> {
    out.lock().unwrap_or_else(|p| p.into_inner())
}

/// Send `m` on `stream`, a record per wire frame.  A write that fails
/// (the device did not read in time, or left) closes the connection,
/// which ends the device's reader and with it every subscription.
pub fn send(out: &Shared, stream: usize, m: &Msg) -> io::Result<()> {
    let mut buf = Vec::new();
    proto::encode(m, &mut buf);
    let mut o = out_of(out);
    let mut rest = &buf[..];
    while let Ok(Some((_, _, used))) = proto::wire::get_frame(rest) {
        if let Err(e) = o.send(stream, &rest[..used]) {
            o.close();
            return Err(e);
        }
        rest = &rest[used..];
    }
    Ok(())
}

pub(crate) fn refuse(out: &Shared, req: u64, code: u64, text: &str) {
    let _ = send(out, CONTROL, &Msg::Refused { req, code, text: text.into() });
}

/// Serve the device until it leaves.
pub fn run(dev: &Device, mut inp: In, out: Out) {
    let out: Shared = Arc::new(Mutex::new(out));
    let subs = Subs::new(dev, &out);
    let reads = Arc::new(AtomicUsize::new(0));
    let mut said_hello = false;
    let mut pinged = false;
    if let Err(e) = inp.set_timeout(Some(dev.heartbeat)) {
        eprintln!("device {}: {e}", dev.name);
        return out_of(&out).close();
    }
    loop {
        let bytes = match inp.recv() {
            Ok(Incoming::Record(_, b)) => b,
            Ok(Incoming::Ping(p)) => {
                pinged = false;
                let _ = out_of(&out).pong(&p);
                continue;
            }
            Ok(Incoming::Pong) => {
                pinged = false;
                continue;
            }
            Ok(Incoming::Closed) => break,
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                if pinged || out_of(&out).ping().is_err() {
                    eprintln!("device {}: answered nothing for two heartbeats", dev.name);
                    break;
                }
                pinged = true;
                continue;
            }
            Err(e) => {
                eprintln!("device {}: {e}", dev.name);
                break;
            }
        };
        pinged = false;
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
        handle(dev, &out, &subs, &reads, m);
    }
    subs.stop_all();
    out_of(&out).close();
}

fn handle(dev: &Device, out: &Shared, subs: &Subs, reads: &Arc<AtomicUsize>, m: Msg) {
    match m {
        // a subscribe for what is followed already starts it again from
        // the cursor given
        Msg::Subscribe { coll: Coll::Panes, cursor, .. } => subs.start(String::new(), What::Panes(cursor)),
        Msg::Subscribe { coll: Coll::Convo, session, cursor } => {
            if session.is_empty() {
                return refuse(out, 0, refusal::UNKNOWN_SESSION, "no session named");
            }
            if subs.convos_but(&session) >= CONVO_SUBS {
                return refuse(out, 0, refusal::TOO_MANY, "four conversations are followed already");
            }
            subs.start(session.clone(), What::Convo(session, cursor));
        }
        Msg::Unsubscribe { coll, session } => subs.stop(if coll == Coll::Panes { "" } else { &session }),
        Msg::ConvoRead { req, session, before, limit, expand } => {
            if reads.fetch_add(1, Ordering::AcqRel) >= READS_PER_DEVICE {
                reads.fetch_sub(1, Ordering::AcqRel);
                return refuse(out, req, refusal::TOO_MANY, "two pages are being read already; ask again when one came");
            }
            let (d, o, n) = (dev.clone(), Arc::clone(out), Arc::clone(reads));
            let spawned = std::thread::Builder::new().name("remote-read".into()).spawn(move || {
                if let Err(e) = page(&d, &o, req, &session, before, limit, expand) {
                    refuse(&o, req, refusal::BAD_REQUEST, &e.to_string());
                }
                n.fetch_sub(1, Ordering::AcqRel);
            });
            if spawned.is_err() {
                reads.fetch_sub(1, Ordering::AcqRel);
                refuse(out, req, refusal::TOO_MANY, "no thread for the read");
            }
        }
        _ => {}
    }
}

pub(crate) fn refused(r: Refused) -> io::Error {
    io::Error::other(format!("{}: {}", r.error, r.message))
}

/// The pane holding `session` now, by a look at the pane list.
pub(crate) fn pane_of(dev: &Device, session: &str) -> io::Result<Option<u64>> {
    let mut ctl = Ctl::open(&dev.control, dev.answer_within)?;
    let list = ctl.request("events.subscribe", obj(vec![]))?.map_err(refused)?;
    let found = list.get("panes").map(Value::arr).unwrap_or(&[]).iter().find(|r| r.str_at("session") == Some(session) && !session.is_empty());
    Ok(found.and_then(|r| r.get("id")?.i64()).map(|i| i as u64))
}

fn page(dev: &Device, out: &Shared, req: u64, session: &str, before: Option<u64>, limit: u32, expand: Option<u64>) -> io::Result<()> {
    let pane = pane_of(dev, session)?.ok_or_else(|| io::Error::other("no pane holds that session"))?;
    let mut args = vec![("target", Value::from(pane.to_string())), ("limit", i64::from(limit.max(1)).into())];
    if let Some(b) = before {
        args.push(("before", b.to_string().into()));
    }
    if let Some(e) = expand {
        args.push(("expand", e.to_string().into()));
    }
    let v = Ctl::open(&dev.control, dev.answer_within)?.request("convo.read", obj(args))?.map_err(refused)?;
    let expanded = v.get("expanded").and_then(Value::bool) == Some(true);
    let older = v.get("older").and_then(Value::bool) == Some(true);
    send(out, BULK, &Msg::ConvoPage { req, session: session.into(), msgs: rows::convo_msgs(&v), older, expanded })
}
