//! The permission class an agent session runs in, as each agent's
//! adapter reads it off the session's record or screen.

/// Bypass runs without asking before a tool; every other mode an agent
/// has (ask, auto, accept edits, plan) asks for something, and is
/// prompting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Bypass,
    Prompting,
}

/// The lower of two readings of a class: bypass only when both say so;
/// one that cannot be read counts as lowest of all.
pub fn lower(a: Option<Class>, b: Option<Class>) -> Option<Class> {
    match (a, b) {
        (Some(Class::Prompting), _) | (_, Some(Class::Prompting)) => Some(Class::Prompting),
        (Some(Class::Bypass), Some(Class::Bypass)) => Some(Class::Bypass),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The record says bypass; a switch since shows only on screen.
    #[test]
    fn class_takes_the_lower_reading() {
        use Class::{Bypass, Prompting};
        assert_eq!(lower(Some(Bypass), Some(Bypass)), Some(Bypass));
        assert_eq!(lower(Some(Bypass), Some(Prompting)), Some(Prompting), "switched down mid-turn");
        assert_eq!(lower(Some(Prompting), Some(Bypass)), Some(Prompting));
        assert_eq!(lower(Some(Bypass), None), None, "screen unread");
        assert_eq!(lower(None, Some(Bypass)), None);
        assert_eq!(lower(None, Some(Prompting)), Some(Prompting));
    }
}
