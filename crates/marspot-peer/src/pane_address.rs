//! A pane's own address: the socket the message process serves for a
//! pane while it is open (`panes`, `mail::post`).

use std::path::{Path, PathBuf};

/// FNV-1a: a short, stable name for a long path.
pub(crate) fn owner_hash(owner: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in owner.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

/// The address of `owner`'s pane `code`, in the socket directory
/// `dir`: the sandbox and the installed app never share one.
pub fn address_for(dir: &Path, owner: &str, code: u16) -> PathBuf {
    dir.join(format!("mp-{:06x}-{code}.sock", owner_hash(owner) >> 40))
}

/// Whether `path` is shaped like a pane address.
pub fn is_address(path: &str) -> bool {
    let name = Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or("");
    let Some((tag, code)) = name.strip_prefix("mp-").and_then(|r| r.strip_suffix(".sock")).and_then(|r| r.split_once('-')) else {
        return false;
    };
    Path::new(path).is_absolute() && tag.len() == 6 && tag.bytes().all(|b| b.is_ascii_hexdigit()) && code.parse::<u16>().is_ok()
}
