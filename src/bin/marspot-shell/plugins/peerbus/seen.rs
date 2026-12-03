//! The message ids an inbox handed over lately.  The message process
//! passes a frame again when the answer that it was taken got lost, so
//! the same message can arrive twice; the second is let go here.

use std::collections::VecDeque;

/// Ids remembered per inbox: far more than can be in flight at once.
const KEEP: usize = 128;

#[derive(Default)]
pub(super) struct Seen {
    ids: VecDeque<String>,
}

impl Seen {
    /// Whether `id` was handed over already; remembered from now on.
    pub(super) fn again(&mut self, id: Option<&str>) -> bool {
        let Some(id) = id else { return false };
        if self.ids.iter().any(|s| s == id) {
            return true;
        }
        if self.ids.len() == KEEP {
            self.ids.pop_front();
        }
        self.ids.push_back(id.to_string());
        false
    }

    pub(super) fn has(&self, id: &str) -> bool {
        self.ids.iter().any(|s| s == id)
    }

    /// Forget `id`: it was not handed over after all.
    pub(super) fn forget(&mut self, id: Option<&str>) {
        if let Some(id) = id {
            self.ids.retain(|s| s != id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_is_handed_over_once_and_the_memory_is_bounded() {
        let mut s = Seen::default();
        assert!(!s.again(Some("a")));
        assert!(s.again(Some("a")));
        assert!(!s.again(None) && !s.again(None), "no id, nothing to tell apart");
        s.forget(Some("a"));
        assert!(!s.again(Some("a")), "a refused message may come again");
        for i in 0..KEEP {
            s.again(Some(&format!("m{i}")));
        }
        assert_eq!(s.ids.len(), KEEP);
        assert!(!s.again(Some("a")), "the oldest went");
    }
}
