//! What a kept pane is owed, from what is seen of it: opened again,
//! its agent started, nothing, or nothing until later.

use std::time::Duration;

use crate::plugins::cold_restore;

/// One kept pane as the observer and the state directory have it.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Seen {
    /// Its session id is known and the app has not closed it.
    pub(crate) open: bool,
    /// Its session process runs and has a shell.
    pub(crate) live: bool,
    /// A program is in front of its shell: the agent, or the person's.
    pub(crate) front: bool,
    /// The program in front is the kept agent.
    pub(crate) agent: bool,
    /// Someone typed into it since its shell started.
    pub(crate) typed: bool,
    /// How long its shell has run.
    pub(crate) shell_age: Duration,
    /// Opened by the keeper in this process: no earlier agent to resume.
    pub(crate) opened_here: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    /// Open a top pane in its directory under its name.
    Open,
    /// Start its agent at the idle shell.
    Start,
    /// Its agent runs; nothing to do.
    Running,
    /// Not yet: its session is coming back, or the cold restore may
    /// still put its last conversation back.
    Wait,
    /// The person has it: it was typed into, or another program is in
    /// front.  Not touched; marked in the sidebar.
    Leave,
}

pub(crate) fn decide(s: &Seen) -> Act {
    if !s.open {
        return Act::Open;
    }
    if !s.live {
        return Act::Wait;
    }
    if s.front {
        return if s.agent { Act::Running } else { Act::Leave };
    }
    if s.typed {
        return Act::Leave;
    }
    // a pane that was there before gets its own conversation back
    // first; only one that is still empty past that gets a new one
    if !s.opened_here && s.shell_age < cold_restore::WINDOW {
        return Act::Wait;
    }
    Act::Start
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen() -> Seen {
        Seen { open: true, live: true, shell_age: Duration::from_secs(10), ..Seen::default() }
    }

    #[test]
    fn a_gone_pane_is_opened_and_an_empty_one_gets_its_agent() {
        assert_eq!(decide(&Seen { open: false, ..seen() }), Act::Open);
        assert_eq!(decide(&Seen { opened_here: true, ..seen() }), Act::Start);
        assert_eq!(decide(&Seen { shell_age: cold_restore::WINDOW, ..seen() }), Act::Start, "the cold restore's window has passed");
    }

    #[test]
    fn a_pane_that_was_there_waits_for_its_session_and_its_cold_restore() {
        assert_eq!(decide(&Seen { live: false, ..seen() }), Act::Wait);
        assert_eq!(decide(&seen()), Act::Wait);
    }

    #[test]
    fn a_pane_typed_into_or_with_a_program_in_front_is_left_alone() {
        assert_eq!(decide(&Seen { typed: true, opened_here: true, ..seen() }), Act::Leave);
        assert_eq!(decide(&Seen { typed: true, shell_age: cold_restore::WINDOW * 2, ..seen() }), Act::Leave);
        assert_eq!(decide(&Seen { front: true, agent: true, ..seen() }), Act::Running);
        assert_eq!(decide(&Seen { front: true, agent: true, typed: true, ..seen() }), Act::Running);
        assert_eq!(decide(&Seen { front: true, ..seen() }), Act::Leave, "another program is in front");
    }
}
