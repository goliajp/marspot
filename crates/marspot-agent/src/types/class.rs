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

/// The class of a session whose record says `written` and whose screen
/// shows `shown`: a mode the screen shows lowers the record's, a screen
/// that shows none (busy output, a dialog over the status line) leaves
/// the record's.
pub fn shown_over(written: Option<Class>, shown: Option<Class>) -> Option<Class> {
    match shown {
        None => written,
        Some(_) => lower(written, shown),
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

    /// A screen that shows no mode is no reading; one that shows a mode
    /// still lowers the record's.
    #[test]
    fn class_shown_over_written() {
        use Class::{Bypass, Prompting};
        assert_eq!(shown_over(Some(Bypass), None), Some(Bypass), "status line not visible");
        assert_eq!(shown_over(Some(Bypass), Some(Prompting)), Some(Prompting), "switched down mid-turn");
        assert_eq!(shown_over(Some(Bypass), Some(Bypass)), Some(Bypass));
        assert_eq!(shown_over(Some(Prompting), None), Some(Prompting));
        assert_eq!(shown_over(Some(Prompting), Some(Bypass)), Some(Prompting));
        assert_eq!(shown_over(None, None), None, "nothing read");
        assert_eq!(shown_over(None, Some(Bypass)), None, "no record");
        assert_eq!(shown_over(None, Some(Prompting)), Some(Prompting));
    }
}
