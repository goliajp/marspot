//! How much a host holds at once.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// hosted sessions, default 16, at most 64
    pub sessions: u32,
    /// helpers at work at once, default 4, at most 8
    pub helpers_running: u32,
    /// helpers waiting to start, default 16, at most 16
    pub helpers_queued: u32,
    /// `say()`s not yet answered, per session, default 64, at most 64
    pub say_backlog: u32,
    /// messages unread in the host's inbox, default 1024, at most 4096
    pub inbox_messages: u32,
    /// bytes unread in the host's inbox, default 4 MiB, at most 16 MiB
    pub inbox_bytes: u32,
    /// seconds a helper that waits for input with its result written is
    /// kept for `say()`s its agent has not taken, default 600, from 1 to
    /// 86400.  Its agent may take one late (a loaded machine, a long
    /// hook), and a helper without a budget would otherwise wait for
    /// one that never comes for good: ten minutes is far past any delay
    /// seen and short against the place a running helper holds
    pub unread_s: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { sessions: 16, helpers_running: 4, helpers_queued: 16, say_backlog: 64, inbox_messages: 1024, inbox_bytes: 4 << 20, unread_s: 600 }
    }
}

impl Limits {
    /// The limits as asked, each held to its maximum.
    pub(crate) fn capped(self) -> Limits {
        Limits {
            sessions: self.sessions.clamp(1, 64),
            helpers_running: self.helpers_running.clamp(1, 8),
            helpers_queued: self.helpers_queued.min(16),
            say_backlog: self.say_backlog.clamp(1, 64),
            inbox_messages: self.inbox_messages.clamp(1, 4096),
            inbox_bytes: self.inbox_bytes.clamp(64 << 10, 16 << 20),
            unread_s: self.unread_s.clamp(1, 86_400),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_are_held_to_their_maximums() {
        let l = Limits { sessions: 1000, helpers_running: 99, helpers_queued: 1000, say_backlog: 1000, inbox_messages: 1 << 20, inbox_bytes: u32::MAX, unread_s: u32::MAX }.capped();
        assert_eq!((l.sessions, l.helpers_running, l.helpers_queued, l.say_backlog), (64, 8, 16, 64));
        assert_eq!((l.inbox_messages, l.inbox_bytes, l.unread_s), (4096, 16 << 20, 86_400));
        let l = Limits { sessions: 0, helpers_running: 0, helpers_queued: 0, say_backlog: 0, inbox_messages: 0, inbox_bytes: 0, unread_s: 0 }.capped();
        assert_eq!((l.sessions, l.helpers_running, l.helpers_queued, l.say_backlog), (1, 1, 0, 1));
        assert_eq!((l.inbox_messages, l.inbox_bytes, l.unread_s), (1, 64 << 10, 1));
    }
}
