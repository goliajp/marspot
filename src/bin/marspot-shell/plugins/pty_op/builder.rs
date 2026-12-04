//! Building a [`PtyOp`]: its steps and how it presents itself.

use super::*;

impl PtyOp {
    /// Where the step called `label` sits, for a run that has to
    /// resume part-way through.
    ///
    /// A re-armed run used to be told to start at a number written
    /// down beside the script. Inserting a step anywhere before it
    /// moves what that number points at, silently -- putting a capture
    /// of the composer at the front sent a re-arm into the middle of
    /// the teardown instead of to the wake it was meant to park on,
    /// and only a test standing on that exact step noticed. A name
    /// survives the edit; a position does not.
    pub fn index_of(&self, label: &str) -> Option<usize> {
        self.steps.iter().position(|s| s.label == label)
    }

    pub fn new(name: &'static str) -> Self {
        Self {
            name,
            steps: Vec::new(),
            hold_screen: false,
            lock_keys: true,
            escape_hatch: true,
            badge: None,
            on_end: None,
            origin: Origin::Marspot,
            wake_bound: None,
            card: None,
            answer: None,
        }
    }
    pub fn on_end(mut self, f: OnEnd) -> Self {
        self.on_end = Some(f);
        self
    }
    pub fn step(mut self, s: Step) -> Self {
        self.steps.push(s);
        self
    }
    /// Swallow the user's keys while it runs.  On by default: a script
    /// that types needs the pane to itself.  Off for a *delivery* — the
    /// user may keep typing in a pane something was handed to.
    pub fn lock_keys(mut self, on: bool) -> Self {
        self.lock_keys = on;
        self
    }
    pub fn hold_screen(mut self, on: bool) -> Self {
        self.hold_screen = on;
        self
    }
    pub fn escape_hatch(mut self, on: bool) -> Self {
        self.escape_hatch = on;
        self
    }
    pub fn badge(mut self, text: impl Into<String>) -> Self {
        self.badge = Some(text.into());
        self
    }
    pub fn card(mut self, card: card::Card) -> Self {
        self.card = Some(card);
        self
    }
    /// Answer the dialogs `a` takes on while a first frame is awaited;
    /// see [`answer`].
    pub fn answering(mut self, a: answer::Answerer) -> Self {
        self.answer = Some(a);
        self
    }
}
