//! Just enough of Rust's lexical rules to find where a block ends:
//! braces in comments and in string, raw string, byte string and char
//! literals are text, not structure.

/// The byte offset of the `}` that closes the `{` at `open` in `text`,
/// or the end of the text when nothing closes it.
pub fn block_end(text: &str, open: usize) -> usize {
    let b = text.as_bytes();
    let mut depth = 0usize;
    let mut k = open;
    while k < b.len() {
        match b[k] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return k;
                }
            }
            b'/' if b.get(k + 1) == Some(&b'/') => k = text[k..].find('\n').map_or(b.len(), |n| k + n),
            b'/' if b.get(k + 1) == Some(&b'*') => k = block_comment_end(b, k),
            b'"' => k = quoted_end(b, k),
            b'r' if raw_start(b, k).is_some() => k = raw_end(text, k),
            b'\'' => k = char_end(b, k),
            _ => {}
        }
        k += 1;
    }
    b.len()
}

/// The last byte of the (nestable) block comment opening at `k`.
fn block_comment_end(b: &[u8], mut k: usize) -> usize {
    let mut depth = 0;
    while k + 1 < b.len() {
        match (b[k], b[k + 1]) {
            (b'/', b'*') => {
                depth += 1;
                k += 2;
            }
            (b'*', b'/') => {
                depth -= 1;
                k += 2;
                if depth == 0 {
                    return k - 1;
                }
            }
            _ => k += 1,
        }
    }
    b.len()
}

/// The closing quote of the string opening at `k`.
fn quoted_end(b: &[u8], mut k: usize) -> usize {
    k += 1;
    while k < b.len() && b[k] != b'"' {
        k += if b[k] == b'\\' { 2 } else { 1 };
    }
    k
}

/// The number of `#`s of a raw string starting at `k` (`r"`, `r#"`,
/// `br#"`), when one does: not a longer identifier ending in r.
fn raw_start(b: &[u8], k: usize) -> Option<usize> {
    let before = k.checked_sub(1).map(|i| b[i]);
    let prefix_ok = match before {
        Some(b'b') => k < 2 || !(b[k - 2].is_ascii_alphanumeric() || b[k - 2] == b'_'),
        Some(c) => !(c.is_ascii_alphanumeric() || c == b'_'),
        None => true,
    };
    let hashes = b[k + 1..].iter().take_while(|&&c| c == b'#').count();
    (prefix_ok && b.get(k + 1 + hashes) == Some(&b'"')).then_some(hashes)
}

/// The last byte of the raw string starting at `k`.
fn raw_end(text: &str, k: usize) -> usize {
    let hashes = raw_start(text.as_bytes(), k).unwrap_or(0);
    let close = format!("\"{}", "#".repeat(hashes));
    let body = k + 2 + hashes;
    text[body..].find(&close).map_or(text.len(), |n| body + n + close.len() - 1)
}

/// The closing quote of a char literal at `k`, or `k` itself for a
/// lifetime or label (`'a`, `'outer:`).
fn char_end(b: &[u8], k: usize) -> usize {
    if b.get(k + 1) == Some(&b'\\') {
        // past the escaped byte, which may itself be a quote (`'\''`)
        let mut j = k + 3;
        while j < b.len() && b[j] != b'\'' {
            j += 1;
        }
        return j;
    }
    // one character, which may take up to four bytes
    let width = match b.get(k + 1) {
        Some(&c) if c >= 0xf0 => 4,
        Some(&c) if c >= 0xe0 => 3,
        Some(&c) if c >= 0xc0 => 2,
        _ => 1,
    };
    if b.get(k + 1 + width) == Some(&b'\'') { k + 1 + width } else { k }
}
