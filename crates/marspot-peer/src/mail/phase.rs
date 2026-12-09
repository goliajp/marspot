//! Where an open message stands, in the order it gets there.

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Phase {
    /// Asks for no answer, and waits for a turn of its pane (`hold`).
    Held,
    Accepted,
    Handed,
    Started,
    Answered,
    HandedBack,
    Read,
    Lapsed,
    Failed,
}

impl Phase {
    const ALL: [Phase; 9] = [
        Phase::Held,
        Phase::Accepted,
        Phase::Handed,
        Phase::Started,
        Phase::Answered,
        Phase::HandedBack,
        Phase::Read,
        Phase::Lapsed,
        Phase::Failed,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Phase::Held => "held",
            Phase::Accepted => "accepted",
            Phase::Handed => "handed",
            Phase::Started => "started",
            Phase::Answered => "answered",
            Phase::HandedBack => "handed_back",
            Phase::Read => "read",
            Phase::Lapsed => "lapsed",
            Phase::Failed => "failed",
        }
    }

    pub fn parse(s: &str) -> Option<Phase> {
        Phase::ALL.into_iter().find(|p| p.name() == s)
    }
}
