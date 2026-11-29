//! The badge's model and effort, and how it is drawn.

/// What the badge says about a pane's claude, past the profile tag.
///
/// The two travel together because every source that names one names
/// the other in the same breath — the status line's payload, the
/// assistant record, the startup banner's `Fable 5 with high effort`
/// — and splitting them would mean each source answering half a
/// question twice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::plugins::claudecode) struct ModelBadge {
    pub(in crate::plugins::claudecode) model: String,
    /// `None` where the source did not say: a model with no effort
    /// setting at all, or a claude too old to report one.  Rendered
    /// as absence rather than as a guess.
    pub(in crate::plugins::claudecode) effort: Option<String>,
}

impl ModelBadge {
    pub(in crate::plugins::claudecode) fn new(model: String, effort: Option<String>) -> Self {
        Self { model, effort }
    }

    /// `opus5` / `opus5·high`: the model by the short name every
    /// other place gives it, so `model` stays the form the rest of
    /// this plugin compares.
    ///
    /// The interpunct is claude's own separator on the banner line it
    /// reads this off (`Fable 5 with high effort · Claude Max`), so
    /// the badge and the screen it describes are punctuated alike.
    pub(in crate::plugins::claudecode) fn render(&self) -> String {
        let model = marspot_term::agent::short_label(marspot_term::agent::AgentKind::Claude, &self.model);
        match &self.effort {
            Some(e) => format!("{model}\u{b7}{e}"),
            None => model,
        }
    }
}

/// Normalise an effort level (`high`, `xhigh`, `medium`, …).
///
/// Same shape as `short_model` and for the same reason: anything that
/// is not a plain ASCII word is prose we grabbed by accident, and the
/// badge is better off saying nothing than saying that.
pub(in crate::plugins::claudecode) fn short_effort(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() || t.len() > 8 || !t.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    Some(t.to_ascii_lowercase())
}
