//! A client of the shell's control socket: one JSON request per line,
//! one answer line, and for a subscription a line per change after it.
//! Each subscription has a connection of its own; closing it (from any
//! thread, through [`Ctl::closer`]) ends the subscription in the shell.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use marspot_json::Value;

/// The longest line read: a page of 50 messages at their caps, or one
/// message in full, fits with room.
const MAX_LINE: u64 = 4 * 1024 * 1024;

pub struct Ctl {
    r: BufReader<UnixStream>,
    w: UnixStream,
}

/// A refusal the shell answered with: its word and its message.
#[derive(Debug, Clone, PartialEq)]
pub struct Refused {
    pub error: String,
    pub message: String,
}

pub fn obj(kv: Vec<(&str, Value)>) -> Value {
    Value::Obj(kv.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

impl Ctl {
    /// Connect to `sock`; a request or an answer that takes longer than
    /// `within` fails, so a shell that stopped answering holds no thread.
    pub fn open(sock: &Path, within: Duration) -> io::Result<Ctl> {
        let w = UnixStream::connect(sock)?;
        w.set_read_timeout(Some(within))?;
        w.set_write_timeout(Some(within))?;
        Ok(Ctl { r: BufReader::new(w.try_clone()?), w })
    }

    /// After a subscription's answer: its changes come when they come,
    /// so reads wait without a deadline (ending it is a [`Ctl::closer`]'s job).
    pub fn follow(&self) {
        // macOS refuses the option once the shell hung up; the next read
        // then sees the end, as it would have anyway
        let _ = self.w.set_read_timeout(None);
    }

    /// A handle that ends this connection from another thread.
    pub fn closer(&self) -> io::Result<UnixStream> {
        self.w.try_clone()
    }

    /// Send `op` with `args` and read its answer.
    pub fn request(&mut self, op: &str, args: Value) -> io::Result<Result<Value, Refused>> {
        let line = obj(vec![("v", Value::from(1i64)), ("op", op.into()), ("args", args)]).to_json();
        self.w.write_all(format!("{line}\n").as_bytes())?;
        let v = self.line()?.ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))?;
        if v.get("ok").and_then(Value::bool) == Some(true) {
            return Ok(Ok(v.get("result").cloned().unwrap_or(Value::Null)));
        }
        Ok(Err(Refused { error: v.str_at("error").unwrap_or("internal").into(), message: v.str_at("message").unwrap_or("").into() }))
    }

    /// The next line, parsed; None at the end of the connection.
    pub fn line(&mut self) -> io::Result<Option<Value>> {
        let mut buf = Vec::new();
        let n = (&mut self.r).take(MAX_LINE).read_until(b'\n', &mut buf)?;
        if n == 0 {
            return Ok(None);
        }
        if buf.last() != Some(&b'\n') {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "a control line too long or cut short"));
        }
        let text = std::str::from_utf8(&buf).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "a control line is not UTF-8"))?;
        marspot_json::parse(text).map(Some).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }
}

/// A 64-bit number the shell wrote as a decimal string.
pub fn big(v: &Value, k: &str) -> u64 {
    match v.get(k) {
        Some(Value::Str(s)) => s.parse().unwrap_or(0),
        Some(n) => n.i64().unwrap_or(0).max(0) as u64,
        None => 0,
    }
}
