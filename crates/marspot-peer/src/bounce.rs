//! Reading frames off a connection one bounded line at a time, and
//! telling a message's sender it did not get through.
//!
//! Every socket that takes frames from other processes caps a line at
//! [`frame::MAX_LINE`] and answers a message it cannot take with a
//! receipt to its sender, so nothing is dropped in silence: not a
//! message that waited too long, not one that found no room, and not one
//! on a connection over the cap of connections served at once.

use std::io::{BufRead, BufReader, Read};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use crate::frame::{self, DropReason, Inbound, Receipt};

/// How long a connection turned away gets to say what it carries.
pub const TURN_AWAY_READ: Duration = Duration::from_secs(2);

/// Why a connection over the cap is turned away.
pub const BUSY: &str = "the recipient is busy with other connections; nothing was delivered";

/// Each whole line `conn` carries, newline included, until it closes,
/// times out after `timeout` of quiet, or sends a line longer than
/// [`frame::MAX_LINE`]: the rest of that line cannot be told from the
/// next, so reading stops there.
pub fn read_lines(conn: UnixStream, timeout: Duration, mut each: impl FnMut(String)) {
    let _ = conn.set_read_timeout(Some(timeout));
    let mut reader = BufReader::new(conn.take(0));
    let mut line = String::new();
    loop {
        line.clear();
        reader.get_mut().set_limit(frame::MAX_LINE as u64 + 1);
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(n) if n > frame::MAX_LINE || !line.ends_with('\n') => return,
            Ok(_) => each(std::mem::take(&mut line)),
        }
    }
}

/// For a message frame `line` that did not get through: where its
/// sender takes a receipt, and the receipt `r` for it, from `address`.
/// None for any other frame, and for a message without a reply address.
pub fn receipt(line: &str, address: &str, r: Receipt, why: &str) -> Option<(String, String)> {
    let Inbound::User(f) = frame::parse_line(line.trim_end()).ok()? else { return None };
    let to = f.from.as_deref()?.strip_prefix("uds:")?.to_string();
    Some((to, frame::receipt_line(r, address, f.msg_id.as_deref(), why)))
}

/// A connection over the cap: read what it carries for a short while,
/// and hand a dropped receipt for each message to `deliver` as `(to,
/// receipt)`.  Run on the accepting thread, so it holds up no more than
/// one connection at a time.
pub fn turn_away(conn: UnixStream, address: &str, deliver: impl Fn(&str, &str)) {
    read_lines(conn, TURN_AWAY_READ, |line| {
        if let Some((to, r)) = receipt(&line, address, Receipt::Dropped(DropReason::QueueFull), BUSY) {
            deliver(&to, &r);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn lines_stop_at_one_too_long_and_a_busy_connection_gets_receipts() {
        let (mut a, b) = UnixStream::pair().unwrap();
        let msg = frame::user_line("hi", "uds:/tmp/s.sock", frame::Priority::Next, "m-1");
        let first = msg.clone();
        let writer = std::thread::spawn(move || {
            a.write_all(first.as_bytes()).unwrap();
            a.write_all(b"{\"type\":\"control\",\"action\":\"x\"}\n").unwrap();
            // the reader stops partway; what it never reads fails here
            let _ = a.write_all(&vec![b'x'; frame::MAX_LINE + 8]);
        });
        let mut got = Vec::new();
        read_lines(b, Duration::from_secs(5), |l| got.push(l));
        writer.join().unwrap();
        assert_eq!(got.len(), 2, "the long line ends the reading");
        assert_eq!(got[0], msg);

        let (mut a, b) = UnixStream::pair().unwrap();
        a.write_all(msg.as_bytes()).unwrap();
        drop(a);
        let sent = std::cell::RefCell::new(Vec::new());
        turn_away(b, "uds:/tmp/r.sock", |to, r| sent.borrow_mut().push((to.to_string(), r.to_string())));
        let sent = sent.into_inner();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "/tmp/s.sock");
        let v = crate::json::parse(sent[0].1.trim_end()).unwrap();
        assert_eq!((v.str_at("status"), v.str_at("drop_reason"), v.str_at("orig_msg_id")), (Some("dropped"), Some("queue-full"), Some("m-1")));
    }
}
