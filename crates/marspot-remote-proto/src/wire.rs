//! The frame and field layer.
//!
//! A frame is `type: u16 little-endian | body length: varint | body`.
//! A body is a run of fields, each `tag: varint | length: varint |
//! content`.  Content is a varint for numbers and flags, UTF-8 for
//! text, and another body for a nested record.  A tag may repeat; a
//! repeated tag is a list.  A reader skips a tag it does not know and a
//! frame type it does not know, which is what lets either side add
//! fields and messages without breaking the other.

/// The largest frame body accepted or produced: room for one expanded
/// answer (256 KiB) with its fields.
pub const MAX_BODY: usize = 512 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    /// A varint ran past ten bytes or past the end of its body.
    BadVarint,
    /// A frame body or a field said it is longer than allowed or than
    /// what holds it.
    TooLong,
    /// A text field is not UTF-8.
    BadText,
    /// A number does not fit the field it is in.
    BadNumber,
}

pub fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// The varint at the start of `b` and its length; `None` when `b` ends
/// before it does.
pub fn get_varint(b: &[u8]) -> Result<Option<(u64, usize)>, DecodeError> {
    let mut v = 0u64;
    for (i, byte) in b.iter().enumerate() {
        if i == 10 || (i == 9 && *byte > 1) {
            return Err(DecodeError::BadVarint);
        }
        v |= u64::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            return Ok(Some((v, i + 1)));
        }
    }
    if b.len() >= 10 {
        Err(DecodeError::BadVarint)
    } else {
        Ok(None)
    }
}

/// Writes the fields of one body.
#[derive(Default)]
pub struct Body {
    pub buf: Vec<u8>,
}

impl Body {
    pub fn uint(&mut self, tag: u64, v: u64) {
        let mut tmp = Vec::with_capacity(10);
        put_varint(&mut tmp, v);
        self.bytes(tag, &tmp);
    }

    /// A number written only when it is not zero; a missing field reads
    /// back as zero.
    pub fn uint_nz(&mut self, tag: u64, v: u64) {
        if v != 0 {
            self.uint(tag, v);
        }
    }

    pub fn opt_uint(&mut self, tag: u64, v: Option<u64>) {
        if let Some(v) = v {
            self.uint(tag, v);
        }
    }

    pub fn flag(&mut self, tag: u64, v: bool) {
        if v {
            self.uint(tag, 1);
        }
    }

    pub fn text(&mut self, tag: u64, s: &str) {
        if !s.is_empty() {
            self.bytes(tag, s.as_bytes());
        }
    }

    pub fn nested(&mut self, tag: u64, inner: &Body) {
        self.bytes(tag, &inner.buf);
    }

    pub fn bytes(&mut self, tag: u64, b: &[u8]) {
        put_varint(&mut self.buf, tag);
        put_varint(&mut self.buf, b.len() as u64);
        self.buf.extend_from_slice(b);
    }
}

/// Append one whole frame to `out`.
pub fn put_frame(out: &mut Vec<u8>, ty: u16, body: &Body) {
    debug_assert!(
        body.buf.len() <= MAX_BODY,
        "a frame body over the cap: {}",
        body.buf.len()
    );
    out.extend_from_slice(&ty.to_le_bytes());
    put_varint(out, body.buf.len() as u64);
    out.extend_from_slice(&body.buf);
}

/// The frame at the start of `b`: its type, its body and the bytes it
/// takes; `None` while `b` holds only part of it.
pub fn get_frame(b: &[u8]) -> Result<Option<(u16, &[u8], usize)>, DecodeError> {
    if b.len() < 2 {
        return Ok(None);
    }
    let ty = u16::from_le_bytes([b[0], b[1]]);
    let Some((len, n)) = get_varint(&b[2..])? else {
        return Ok(None);
    };
    if len > MAX_BODY as u64 {
        return Err(DecodeError::TooLong);
    }
    let start = 2 + n;
    let end = start + len as usize;
    if b.len() < end {
        return Ok(None);
    }
    Ok(Some((ty, &b[start..end], end)))
}

/// The fields of one body, in order.
pub struct Fields<'a> {
    rest: &'a [u8],
}

impl<'a> Fields<'a> {
    pub fn new(body: &'a [u8]) -> Self {
        Fields { rest: body }
    }
}

impl<'a> Iterator for Fields<'a> {
    type Item = Result<(u64, &'a [u8]), DecodeError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.rest.is_empty() {
            return None;
        }
        let r = self.take();
        // after an error nothing past it can be read, so it is the last item
        if r.is_err() {
            self.rest = &[];
        }
        Some(r)
    }
}

impl<'a> Fields<'a> {
    fn take(&mut self) -> Result<(u64, &'a [u8]), DecodeError> {
        let whole = |r: Result<Option<(u64, usize)>, DecodeError>| r?.ok_or(DecodeError::BadVarint);
        let (tag, n) = whole(get_varint(self.rest))?;
        let (len, m) = whole(get_varint(&self.rest[n..]))?;
        let start = n + m;
        let avail = (self.rest.len() - start) as u64;
        if len > avail {
            return Err(DecodeError::TooLong);
        }
        let end = start + len as usize;
        let content = &self.rest[start..end];
        self.rest = &self.rest[end..];
        Ok((tag, content))
    }
}

/// A field's content read as a number.
pub fn uint(content: &[u8]) -> Result<u64, DecodeError> {
    match get_varint(content)? {
        Some((v, n)) if n == content.len() => Ok(v),
        _ => Err(DecodeError::BadVarint),
    }
}

pub fn uint_as<T: TryFrom<u64>>(content: &[u8]) -> Result<T, DecodeError> {
    T::try_from(uint(content)?).map_err(|_| DecodeError::BadNumber)
}

pub fn text(content: &[u8]) -> Result<String, DecodeError> {
    std::str::from_utf8(content)
        .map(str::to_owned)
        .map_err(|_| DecodeError::BadText)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varints_round_trip_and_reject_overlong() {
        for v in [0, 1, 127, 128, 300, u32::MAX as u64, u64::MAX] {
            let mut b = Vec::new();
            put_varint(&mut b, v);
            assert_eq!(get_varint(&b), Ok(Some((v, b.len()))));
            assert_eq!(
                get_varint(&b[..b.len() - 1]),
                Ok(None),
                "a cut varint is not complete: {v}"
            );
        }
        assert_eq!(get_varint(&[0xff; 11]), Err(DecodeError::BadVarint));
        assert_eq!(
            get_varint(&[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x02]),
            Err(DecodeError::BadVarint)
        );
    }

    #[test]
    fn a_frame_waits_for_its_whole_body_and_refuses_an_oversized_one() {
        let mut body = Body::default();
        body.text(1, "hello");
        let mut out = Vec::new();
        put_frame(&mut out, 7, &body);
        for cut in 0..out.len() {
            assert_eq!(get_frame(&out[..cut]), Ok(None), "cut at {cut}");
        }
        let (ty, b, used) = get_frame(&out).unwrap().unwrap();
        assert_eq!((ty, used), (7, out.len()));
        let f: Vec<_> = Fields::new(b).collect::<Result<_, _>>().unwrap();
        assert_eq!(f, vec![(1, &b"hello"[..])]);

        let mut big = vec![7, 0];
        put_varint(&mut big, MAX_BODY as u64 + 1);
        assert_eq!(get_frame(&big), Err(DecodeError::TooLong));
    }

    #[test]
    fn a_field_longer_than_its_body_is_an_error() {
        let mut b = Vec::new();
        put_varint(&mut b, 1);
        put_varint(&mut b, 9);
        b.extend_from_slice(b"abc");
        let r: Result<Vec<_>, _> = Fields::new(&b).collect();
        assert_eq!(r, Err(DecodeError::TooLong));
    }

    #[test]
    fn a_bad_varint_ends_the_fields() {
        let mut b = Vec::new();
        put_varint(&mut b, 1);
        put_varint(&mut b, 1);
        b.push(b'x');
        b.push(0x80);
        let all: Vec<_> = Fields::new(&b).take(5).collect();
        assert_eq!(
            all,
            vec![Ok((1, &b"x"[..])), Err(DecodeError::BadVarint)],
            "the error is reported once and the iterator ends"
        );
        let all: Vec<_> = Fields::new(&[0xff; 11]).take(5).collect();
        assert_eq!(all, vec![Err(DecodeError::BadVarint)]);
    }
}
