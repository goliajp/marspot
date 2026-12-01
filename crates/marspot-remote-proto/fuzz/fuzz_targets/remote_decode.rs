#![no_main]
//! Fuzz the remote protocol's decoder.
//!
//! Contract under test: any bytes decode to messages or to an error,
//! never a panic; a decoded message encodes to frames that decode
//! again; and encoding is stable from then on (the caps applied by the
//! first encode change nothing the second time).

use libfuzzer_sys::fuzz_target;
use marspot_remote_proto::{Msg, decode, encode};

fn decode_all(mut b: &[u8]) -> Vec<Msg> {
    let mut out = Vec::new();
    while let Ok(Some((m, used))) = decode(b) {
        assert!(used > 0 && used <= b.len());
        out.push(m);
        b = &b[used..];
    }
    out
}

fuzz_target!(|data: &[u8]| {
    for m in decode_all(data) {
        let mut once = Vec::new();
        encode(&m, &mut once);
        let again = decode_all(&once);
        if !matches!(m, Msg::Unknown { .. }) {
            assert!(!again.is_empty(), "{m:?} encoded to nothing that decodes");
        }
        let mut twice = Vec::new();
        again.iter().for_each(|m| encode(m, &mut twice));
        assert_eq!(once, twice, "encoding is not stable for {m:?}");
    }
});
