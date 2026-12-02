//! What the feed read of the account a piece of work was put on, as the
//! pick weighed it: the work's model against its own limit, where it has
//! one, and the account's week.

use crate::plugins::allocation::Class;
use crate::plugins::allocation::room::same_model;
use crate::plugins::claudecode::quota::Room;
use crate::plugins::claudecode::quota::helper_pick;
use crate::plugins::handoff::Agent;

#[derive(Debug, Clone, Default, PartialEq)]
pub(in crate::plugins) struct Readings {
    /// The model's own limit, as the feed labels it, and the share of it
    /// used where read; `None` for a model with no limit of its own.
    pub cap: Option<(String, Option<f64>)>,
    /// The share of the account's week used, where read.
    pub week: Option<f64>,
}

/// The feed's label for the Fable limit.
const FABLE: &str = "fable";

/// The readings of `room` for work on `model` (as the feed labels models,
/// `None` for the account's default) of `agent`.  A Fable model always
/// has its limit, labelled as the feed labels it, read or not.
pub(in crate::plugins) fn of(agent: Agent, room: Option<&Room>, model: Option<&str>) -> Readings {
    let fable = agent == Agent::Claude && helper_pick::claude_class(model) == Class::Restricted;
    let fable_unread = || fable.then(|| (FABLE.to_string(), None));
    match room {
        Some(Room::Known { util_7d, models, .. }) => {
            let cap = model.and_then(|m| models.iter().find(|(label, _)| same_model(m, label))).cloned();
            Readings { cap: cap.or_else(fable_unread), week: *util_7d }
        }
        _ => Readings { cap: fable_unread(), week: None },
    }
}

/// The model as the feed labels its cap.  Codex buckets are named by
/// the model's last word (`gpt-5.3-codex-spark` is `spark`).
pub(in crate::plugins) fn feed_model(agent: Agent, model: Option<&str>) -> Option<String> {
    let m = model?.to_ascii_lowercase();
    Some(match agent {
        Agent::Codex => m.rsplit('-').next().unwrap_or(&m).to_string(),
        Agent::Claude => m.strip_prefix("claude-").unwrap_or(&m).to_string(),
        _ => m,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The model's own limit by the feed's label where it lists one,
    /// none for a model it does not; an unread account reads as unknown,
    /// with a Fable model's limit still there under the feed's label.
    #[test]
    fn runs_line_readings_name_the_models_own_limit_only_where_it_has_one() {
        let room = Room::Known {
            status: "allowed".into(),
            util_5h: None,
            util_7d: Some(0.05),
            reset_7d: 0,
            models: vec![("fable".into(), Some(0.03)), ("spark".into(), None)],
            models_measured_at: 0,
            measured_at: 0,
        };
        let known = |m| of(Agent::Claude, Some(&room), m);
        assert_eq!(known(Some("fable-5-2")), Readings { cap: Some(("fable".into(), Some(0.03))), week: Some(0.05) });
        assert_eq!(known(Some("opus-4-7")), Readings { cap: None, week: Some(0.05) });
        assert_eq!(known(None), Readings { cap: None, week: Some(0.05) });
        assert_eq!(of(Agent::Codex, Some(&room), Some("spark")), Readings { cap: Some(("spark".into(), None)), week: Some(0.05) });
        assert_eq!(of(Agent::Claude, Some(&Room::Unknown), Some("fable-5-2")), Readings { cap: Some(("fable".into(), None)), week: None });
        let mut no_fable_entry = room.clone();
        if let Room::Known { models, .. } = &mut no_fable_entry {
            models.retain(|(label, _)| label != "fable");
        }
        assert_eq!(
            of(Agent::Claude, Some(&no_fable_entry), Some("fable-5-2")),
            Readings { cap: Some(("fable".into(), None)), week: Some(0.05) },
            "a read account whose feed lists no Fable limit still shows it, unread"
        );
        assert_eq!(of(Agent::Claude, None, Some("opus-4-7")), Readings::default());
        assert_eq!(of(Agent::Codex, None, Some("spark")), Readings::default());
    }
}
