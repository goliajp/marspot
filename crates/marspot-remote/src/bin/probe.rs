//! A device for the end-to-end tests.
//!
//! `marspot-remote-probe keygen <key file> <device id hex>` makes a P-256
//! device key and prints its `devices.tsv` line.
//!
//! `marspot-remote-probe watch <host:port> <identity hex> <key file>
//! <device id hex> <want> <seconds> <plain dump> <raw dump>` connects,
//! subscribes to the panes, then to the conversation of the first
//! claude pane, reads a page back and one message in full, and once it
//! holds `want` messages (or the time is up) prints them in order, one
//! per line: `msg TAB role TAB tool TAB status TAB first line`.  Every
//! record's plaintext is appended to the plain dump and every message
//! as it came over the socket to the raw dump.

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::time::{Duration, Instant};

use grpcx_crypto::EcdsaP256;
use grpcx_crypto::e2e::{DeviceProof, InitiatorConfig, InitiatorMode};
use marspot_remote::{E2E_VERSIONS, keys, link, ws};
use marspot_remote_proto::{self as proto, Coll, ConvoMsg, Msg};

fn fail(e: impl std::fmt::Display) -> ! {
    eprintln!("probe: {e}");
    std::process::exit(1);
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a.first().map(String::as_str) {
        Some("keygen") if a.len() == 3 => keygen(&a[1], &a[2]),
        Some("watch") if a.len() == 9 => {
            let n = |i: usize| a[i].parse::<u64>().unwrap_or_else(|e| fail(e));
            if let Err(e) = watch(&a[1], &a[2], &a[3], &a[4], n(5) as usize, Duration::from_secs(n(6)), &a[7], &a[8]) {
                fail(e);
            }
        }
        _ => fail("usage: keygen <key> <id> | watch <addr> <identity> <key> <id> <want> <seconds> <plain> <raw>"),
    }
}

fn keygen(path: &str, id: &str) {
    let pkcs8 = EcdsaP256::generate_pkcs8().unwrap_or_else(|e| fail(format!("{e:?}")));
    let public = EcdsaP256::public_key_of(&pkcs8).unwrap_or_else(|e| fail(format!("{e:?}")));
    std::fs::write(path, &pkcs8).unwrap_or_else(|e| fail(e));
    println!("{id}\t{}\tsig\tprobe", keys::hex(&public));
}

fn role(m: &ConvoMsg) -> String {
    format!("{:?}", m.role).to_lowercase()
}

#[allow(clippy::too_many_arguments)] // one line of the test's command
fn watch(addr: &str, identity: &str, key: &str, id: &str, want: usize, within: Duration, plain: &str, raw: &str) -> io::Result<()> {
    let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidInput, what.to_string());
    let responder_identity: [u8; 32] = keys::unhex(identity).and_then(|v| v.try_into().ok()).ok_or_else(|| bad("identity"))?;
    let device_id = keys::unhex(id).ok_or_else(|| bad("device id"))?;
    let pkcs8 = std::fs::read(key)?;
    let (mut r, mut w) = ws::connect(addr, "/")?;
    let deadline = Instant::now() + within;
    r.set_timeout(Some(within))?;
    let cfg = InitiatorConfig { responder_identity, versions: E2E_VERSIONS, mode: InitiatorMode::Full { device_id } };
    let done = link::initiate(&mut r, &mut w, cfg, |challenge| {
        EcdsaP256::sign_der(&pkcs8, challenge).map(DeviceProof::Der).map_err(|e| io::Error::other(format!("{e:?}")))
    })?;
    let raw_file = OpenOptions::new().create(true).append(true).open(raw)?;
    let (mut inp, mut out) = link::split(r, w, done.session)?;
    inp.tap = Some(Box::new(move |b| {
        let _ = (&raw_file).write_all(b);
    }));
    let mut plain_file = OpenOptions::new().create(true).append(true).open(plain)?;
    let send = |out: &mut link::Out, m: &Msg| {
        let mut b = Vec::new();
        proto::encode(m, &mut b);
        out.send(link::CONTROL, &b)
    };
    send(&mut out, &Msg::Hello { min_compat: proto::MIN_COMPAT, current: proto::CURRENT })?;
    send(&mut out, &Msg::Subscribe { coll: Coll::Panes, session: String::new(), cursor: None })?;
    let mut held: BTreeMap<u64, ConvoMsg> = BTreeMap::new();
    let (mut session, mut asked_page, mut paged, mut deltas) = (None::<String>, false, false, 0);
    while Instant::now() < deadline && !(paged && held.len() >= want) {
        let bytes = match inp.recv() {
            Ok(link::Incoming::Record(_, b)) => b,
            Ok(link::Incoming::Ping(p)) => {
                out.pong(&p)?;
                continue;
            }
            Ok(link::Incoming::Pong) => continue,
            Ok(link::Incoming::Closed) => break,
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => break,
            Err(e) => return Err(e),
        };
        plain_file.write_all(&bytes)?;
        let Ok(Some((m, _))) = proto::decode(&bytes) else { return Err(bad("a record that is not a wire frame")) };
        match m {
            Msg::PanesSnapshot { rows, .. } | Msg::PanesDelta { rows, .. } => {
                eprintln!("probe: {} pane rows", rows.len());
                if session.is_none()
                    && let Some(r) = rows.iter().find(|r| r.agent == 1 && !r.session.is_empty())
                {
                    eprintln!("probe: following pane {} session {}", r.id, r.session);
                    send(&mut out, &Msg::Subscribe { coll: Coll::Convo, session: r.session.clone(), cursor: None })?;
                    session = Some(r.session.clone());
                }
            }
            Msg::ConvoSnapshot { msgs, .. } => {
                held = msgs.into_iter().map(|m| (m.seq, m)).collect();
            }
            Msg::ConvoDelta { msgs, .. } => {
                deltas += usize::from(!msgs.is_empty());
                held.extend(msgs.into_iter().map(|m| (m.seq, m)));
            }
            Msg::ConvoPage { req, msgs, expanded, .. } => {
                println!("page\t{req}\t{}\t{expanded}", msgs.len());
                paged = paged || req == 2;
            }
            Msg::Refused { req, code, text } => eprintln!("probe: refused req {req} code {code}: {text}"),
            _ => {}
        }
        if let (Some(s), false, Some((first, _))) = (&session, asked_page, held.iter().next()) {
            let answer = held.values().find(|m| m.role == proto::Role::Assistant).map(|m| m.seq);
            let last = *held.keys().next_back().unwrap_or(first);
            send(&mut out, &Msg::ConvoRead { req: 1, session: s.clone(), before: Some(last), limit: 3, expand: None })?;
            send(&mut out, &Msg::ConvoRead { req: 2, session: s.clone(), before: None, limit: 1, expand: answer.or(Some(*first)) })?;
            asked_page = true;
        }
    }
    println!("deltas\t{deltas}");
    for m in held.values() {
        let status = m.status.map_or(String::new(), |s| format!("{s:?}").to_lowercase());
        println!("msg\t{}\t{}\t{status}\t{}", role(m), m.tool, proto::caps::first_line(&m.text));
    }
    out.close();
    Ok(())
}
