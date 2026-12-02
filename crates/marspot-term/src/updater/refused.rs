//! Releases whose every binary was refused as older than `current/`.
//!
//! Such a release stays the latest one on the feed until the next is
//! published, and without this it would be downloaded, verified and
//! refused again on every poll.  Kept for the life of the process.

use std::sync::Mutex;

/// One entry per tag; a few cover every release that can be the latest
/// within one run.
const CAP: usize = 8;

static REFUSED: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub(super) fn contains(tag: &str) -> bool {
    REFUSED.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|t| t == tag)
}

pub(super) fn remember(tag: &str) {
    let mut refused = REFUSED.lock().unwrap_or_else(|e| e.into_inner());
    if refused.iter().any(|t| t == tag) {
        return;
    }
    if refused.len() == CAP {
        refused.remove(0);
    }
    refused.push(tag.to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_is_kept_once_and_the_oldest_goes_at_the_cap() {
        for i in 0..CAP {
            remember(&format!("9.0.{i}"));
        }
        remember("9.0.0");
        assert_eq!(REFUSED.lock().unwrap().len(), CAP);
        remember("9.1.0");
        assert!(!contains("9.0.0"));
        assert!(contains("9.0.1") && contains("9.1.0"));
        assert_eq!(REFUSED.lock().unwrap().len(), CAP);
    }
}
