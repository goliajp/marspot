//! The `exp` and `sub` claims of a JWT, and nothing else of it.  The
//! token itself is neither kept nor returned.

use marspot_peer::json::{self, Value};

/// Larger than any token a CLI writes.
const MAX_CLAIMS: usize = 64 * 1024;

/// When a JWT ends, in unix seconds.
pub(in crate::plugins) fn exp(token: &str) -> Option<i64> {
    claims(token)?.get("exp")?.i64()
}

/// Whose login a JWT is: the id of the user it was given to.
pub(in crate::plugins) fn subject(token: &str) -> Option<String> {
    claims(token)?.str_at("sub").filter(|s| !s.is_empty()).map(str::to_string)
}

fn claims(token: &str) -> Option<Value> {
    let payload = token.split('.').nth(1)?;
    let mut b64: String = payload
        .chars()
        .map(|c| match c {
            '-' => '+',
            '_' => '/',
            c => c,
        })
        .collect();
    while !b64.len().is_multiple_of(4) {
        b64.push('=');
    }
    let claims = marspot_term::base64::decode(b64.as_bytes(), MAX_CLAIMS)?;
    json::parse(std::str::from_utf8(&claims).ok()?).ok()
}
