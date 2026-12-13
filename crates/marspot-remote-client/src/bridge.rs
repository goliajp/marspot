//! Buffer formats shared by the WebAssembly and native clients.

use marspot_remote_proto::Msg;

use crate::handshake::{Fresh, Pair};
use crate::{Client, Error, json};

pub(crate) fn start(client: &mut Client, input: &[u8]) -> Result<Vec<u8>, Error> {
    let get = |at: usize, count: usize| input.get(at..at + count).ok_or(Error::Malformed);
    let part = |index| get(index, 32)?.try_into().map_err(|_| Error::Malformed);
    let fresh = Fresh {
        ephemeral: part(32)?,
        nonce: part(64)?,
    };
    let (pair, id_at) = match get(96, 1)?[0] {
        0 => (None, 97),
        1 => {
            let key = get(97, 32)?.try_into().map_err(|_| Error::Malformed)?;
            let device_public = get(129, 65)?.try_into().map_err(|_| Error::Malformed)?;
            (Some(Pair { key, device_public }), 194)
        }
        _ => return Err(Error::Malformed),
    };
    client.start(part(0)?, &input[id_at..], &fresh, pair)
}

pub(crate) fn hello(client: &mut Client, input: &[u8]) -> Result<Vec<u8>, Error> {
    let (secret, msg) = input.split_first_chunk().ok_or(Error::Malformed)?;
    client
        .hello(msg, secret)
        .map(|challenge| challenge.to_vec())
}

pub(crate) fn finish(client: &mut Client, input: &[u8]) -> Result<Vec<u8>, Error> {
    client.finish(input.try_into().map_err(|_| Error::Malformed)?)
}

pub(crate) fn session(input: &[u8]) -> Result<String, Error> {
    std::str::from_utf8(input)
        .map(str::to_owned)
        .map_err(|_| Error::Malformed)
}

pub(crate) fn send(client: &mut Client, now_ms: f64, message: &Msg) -> Result<Vec<u8>, Error> {
    let mut output = Vec::new();
    for part in client.send(now_ms, message)? {
        output.extend_from_slice(&(part.len() as u32).to_be_bytes());
        output.extend_from_slice(&part);
    }
    Ok(output)
}

pub(crate) fn recv(client: &mut Client, now_ms: f64, input: &mut [u8]) -> Result<Vec<u8>, Error> {
    let message = client.recv(now_ms, input)?;
    Ok(message
        .map(|message| json::to_json(&message).into_bytes())
        .unwrap_or_default())
}
