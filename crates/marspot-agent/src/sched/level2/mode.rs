//! How a plan was searched.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Every movable pane's choices enumerated jointly.
    Exact,
    /// The active panes' choices enumerated jointly, the others kept.
    Active,
    Search,
}

impl Mode {
    pub fn word(self) -> &'static str {
        match self {
            Mode::Exact => "exact",
            Mode::Active => "active",
            Mode::Search => "search",
        }
    }
}
