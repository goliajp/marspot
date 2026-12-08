//! What a pane learns for itself about its account, from the records
//! the CLI writes into its transcript: that it ran out, or that it
//! could not log in.

use std::path::PathBuf;
use std::time::SystemTime;

use super::fable_need::{ask_of, Ask};
use super::model::short_model;
pub(in crate::plugins) use marspot_agent::quota::room::{Refusal, Window};
#[cfg(test)]
pub(super) use marspot_agent::quota::room::mark_logged_out;
use super::transcript::{record_type, top_level_str};
use super::worker::WorkerCtx;

/// When this session was last told by the API that it had reached a
/// limit, as unix seconds.
///
/// Reads the tail window the scan already has, so it costs nothing
/// beyond the scan of those lines.
///
/// Claude Code records the refusal itself rather than leaving it on
/// the screen: `"isApiErrorMessage":true` on an assistant record whose
/// text is the limit message, with the timestamp it happened. That is
/// what makes this evidence and not a screen-scrape -- and it is the
/// only timely evidence there is, because the usage feed is collected
/// behind what a session is actually spending.
///
/// The texts matched are all read out of the CLI's own templates
/// rather than guessed: the model-limit branch, the credits branches
/// ("Opus 5.5 requires usage credits", "Fable 5 needs usage credits",
/// "You're out of usage credits"), the account-window branch ("You've
/// hit your session limit", "… weekly limit"), which names no model, a
/// model's own cap in the account-window wording ("You've hit your
/// Fable limit"), and a monthly spend limit on usage credits, the
/// account's own or its org's, which names no model either.
/// Deliberately not `rate_limit` or `429`, which a loaded server
/// produces too -- being overloaded is not being out of quota, and
/// moving a pane for it costs a restart for nothing.
///
/// A failed login counts as well: the CLI flags it with its own error
/// code, `authentication_failed`, whichever of its wordings ("Login
/// expired · Please run /login", "OAuth token revoked · …") it shows.
pub(super) fn last_quota_refusal(tail: &str) -> Option<Refusal> {
    let line = tail.lines().rev().find(|l| {
        l.contains("\"isApiErrorMessage\":true") && (says_out_of_quota(l) || says_logged_out(l))
    })?;
    let logged_out = says_logged_out(line);
    let five_hour = ACCOUNT_WINDOWS[..2].iter().any(|w| line.contains(w));
    Some(Refusal {
        at: record_timestamp(line)?,
        model: if logged_out { String::new() } else { refused_model(line) },
        logged_out,
        window: if five_hour { Window::FiveHour } else { Window::Week },
    })
}

impl WorkerCtx {
    /// The newest refusal known for this transcript: what the window
    /// shows now, or what it showed when it was still in there.
    ///
    /// Kept rather than re-derived because the window moves -- see
    /// `last_refusal` for how fast.
    pub(super) fn remember_refusal(&mut self, path: &PathBuf, window: &str) -> Option<Refusal> {
        if let Some(seen) = last_quota_refusal(window) {
            let kept = self.last_refusal.entry(path.clone()).or_insert_with(|| seen.clone());
            if seen.at > kept.at {
                *kept = seen;
            }
        }
        self.last_refusal.get(path).cloned()
    }

    /// What the API has told the claude that started at `started`, read
    /// from the tail window the scan already has.
    ///
    /// Only what this process was told counts. The transcript follows a
    /// session across a profile switch, so a refusal from the account it
    /// just left is still in there and would read as the new account
    /// refusing. An account that really is out refuses the new process
    /// too, and that refusal is newer than its start.
    pub(super) fn told(&mut self, path: Option<&PathBuf>, window: Option<&str>, started: SystemTime) -> Told {
        // remembered per transcript: a refusal leaves the window within
        // minutes on a busy session, and a pane is still shut out after
        let remembered = match (path, window) {
            (Some(path), Some(window)) => self.remember_refusal(path, window),
            (Some(path), None) => self.last_refusal.get(path).cloned(),
            (None, _) => None,
        };
        let own = refused_since(remembered, started);
        let agent = refused_since(window.and_then(last_agent_refusal), started);
        let fable = ask_of(own.as_ref(), agent.as_ref(), || window.and_then(refused_agent_name).unwrap_or_default());
        Told { own, agent, fable }
    }
}

/// What one pane's claude has been refused, as one scan read it.
pub(super) struct Told {
    /// The session's own request.
    pub own: Option<Refusal>,
    /// The newest report of its background agents.
    pub agent: Option<Refusal>,
    /// A request for Fable, from either.
    pub fable: Option<Ask>,
}

/// The quota refusal a background agent of this session ended on, when
/// that is the newest thing any of its background agents reported.
///
/// An agent runs inside claude and writes its own transcript; what the
/// session's transcript gets is the notice the CLI queues when one
/// stops: `<status>failed</status>` and, for an API error, the CLI's
/// text for it with the model the request named. Only that queued
/// record is read, never the same words quoted in a message, and in it
/// only the status and the first summary: a failed notice also carries
/// the agent's last output, which may quote a refusal it never got.
///
/// A later notice from an agent that did not end this way -- finished,
/// or waiting on work of its own -- is that work making progress, and
/// then there is nothing to report. The model is empty when the notice
/// names none.
pub(super) fn last_agent_refusal(tail: &str) -> Option<Refusal> {
    let (line, notice) = last_agent_notice(tail)?;
    let (head, summary) = notice_parts(notice)?;
    if !(head.contains("<status>failed</status>")
        && summary.contains("Agent terminated early due to an API error:")
        && says_out_of_quota(summary))
    {
        return None;
    }
    const SENT: &str = "model sent to the API: ";
    let model = summary.find(SENT).map(|i| &summary[i + SENT.len()..]).map_or(String::new(), |rest| {
        short_model(&rest[..rest.find(')').unwrap_or(rest.len())])
    });
    let five_hour = ACCOUNT_WINDOWS[..2].iter().any(|w| summary.contains(w));
    Some(Refusal {
        at: record_timestamp(line)?,
        model,
        logged_out: false,
        window: if five_hour { Window::FiveHour } else { Window::Week },
    })
}

/// The newest queued notice that a background agent stopped: the
/// record, and the notice's text.
fn last_agent_notice(tail: &str) -> Option<(&str, &str)> {
    tail.lines().rev().find_map(|l| Some((l, agent_notice(l)?)))
}

/// A notice's text before its first summary, and that summary.
fn notice_parts(notice: &str) -> Option<(&str, &str)> {
    let open = notice.find("<summary>")?;
    let body = &notice[open + "<summary>".len()..];
    Some((&notice[..open], &body[..body.find("</summary>")?]))
}

/// The description of the background agent the newest notice is
/// about, from its `Agent "<description>" failed`. Read as the record
/// holds it, so the quotes around it are escaped.
pub(super) fn refused_agent_name(tail: &str) -> Option<String> {
    const OPEN: &str = r#"Agent \""#;
    let (_, notice) = last_agent_notice(tail)?;
    let (_, summary) = notice_parts(notice)?;
    let rest = summary.strip_prefix(OPEN)?;
    Some(rest[..rest.find(r#"\" failed"#)?].to_string())
}

/// The text of a queued notice that a background agent stopped.
fn agent_notice(line: &str) -> Option<&str> {
    if record_type(line)? != "queue-operation" || top_level_str(line, "operation")? != "enqueue" {
        return None;
    }
    top_level_str(line, "content")
        .filter(|c| c.starts_with("<task-notification>") && c.contains("<summary>Agent "))
}

/// The CLI's error code for an account it could not log in to.
fn says_logged_out(line: &str) -> bool {
    line.contains("\"error\":\"authentication_failed\"")
}

/// The model a refusal names, or empty when it cannot be read.
///
/// The CLI's templates put it in fixed places: "You've reached your
/// Fable limit.", "Opus 5.5 requires usage credits." and "Fable 5
/// needs usage credits.".  "You're out of usage credits" and the
/// monthly spend limit name none, and neither does the record around
/// them (its model is `<synthetic>`), so they stand for every model of
/// the account: a pane on a model the plan still covers may be moved
/// for one.
fn refused_model(line: &str) -> String {
    if let Some(name) = model_cap(line) {
        return short_model(name);
    }
    const LIMIT: &str = "You've reached your ";
    if let Some(i) = line.find(LIMIT) {
        let rest = &line[i + LIMIT.len()..];
        return rest.find(" limit").map(|j| short_model(&rest[..j])).unwrap_or_default();
    }
    match CREDIT_MODEL.iter().find_map(|t| line.find(t)) {
        // the text field opens with the model's display name
        Some(j) => short_model(&line[line[..j].rfind('"').map_or(0, |q| q + 1)..j]),
        None => String::new(),
    }
}

/// The refusal a limit line on the screen words, seen at `at`: the
/// same wordings as the transcript's, without its record around them.
pub(super) fn screen_refusal(line: &str, at: i64) -> Option<Refusal> {
    says_out_of_quota(line).then(|| Refusal {
        at,
        model: refused_model(line),
        logged_out: false,
        window: if ACCOUNT_WINDOWS[..2].iter().any(|w| line.contains(w)) { Window::FiveHour } else { Window::Week },
    })
}

/// A refusal, if it reached the claude that started at `started`.
pub(super) fn refused_since(refusal: Option<Refusal>, started: SystemTime) -> Option<Refusal> {
    let start = started.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs() as i64;
    refusal.filter(|r| r.at >= start)
}

/// The ways the CLI says "this account cannot serve you".
fn says_out_of_quota(line: &str) -> bool {
    (line.contains("You've reached your") && line.contains("limit"))
        || CREDIT_MODEL.iter().any(|t| line.contains(t))
        || line.contains("You're out of usage credits")
        || line.contains("monthly spend limit")
        || ACCOUNT_WINDOWS.iter().any(|w| line.contains(w))
        || model_cap(line).is_some()
}

/// The model named in "You've hit your Fable limit · resets …", the
/// wording a model's cap has had since 2026-11-13. Unread, every Fable
/// refusal after that went unnoticed.
///
/// Only a model's name counts: the same opening is used for limits
/// that do not shut the account out.
fn model_cap(line: &str) -> Option<&str> {
    const HIT: &str = "You've hit your ";
    line.match_indices(HIT).find_map(|(i, _)| {
        let rest = &line[i + HIT.len()..];
        let name = &rest[..rest.find(" limit")?];
        let lower = name.to_ascii_lowercase();
        MODEL_FAMILIES.iter().any(|f| lower.starts_with(f)).then_some(name)
    })
}

/// A model that runs only on usage credits the account does not have,
/// after the model's display name.
const CREDIT_MODEL: [&str; 2] = [" requires usage credits", " needs usage credits"];

/// The model families a cap of its own can be named after.
const MODEL_FAMILIES: [&str; 4] = ["fable", "opus", "sonnet", "haiku"];

/// The account-wide windows, as the CLI words running out of them.
///
/// Not "You've hit your" alone: the same opening is used for a fast
/// mode limit, which does not shut the account out.
/// The first two are the five-hour window under its two names.
const ACCOUNT_WINDOWS: [&str; 3] = [
    "You've hit your session limit",
    "You've hit your 5-hour limit",
    "You've hit your weekly limit",
];

/// The `timestamp` field of one transcript record.
fn record_timestamp(line: &str) -> Option<i64> {
    let key = "\"timestamp\":\"";
    let i = line.find(key)? + key.len();
    let rest = &line[i..];
    let end = rest.find('"')?;
    marspot::cc_usage::parse_iso_utc(rest[..end].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Fable refusal as the CLI wrote it on 2026-11-14 (trimmed).
    const FABLE_CAP: &str = concat!(
        r#"{"parentUuid":"p","isSidechain":false,"type":"assistant","timestamp":"2026-11-14T00:50:01.266Z","#,
        r#""message":{"model":"<synthetic>","role":"assistant","content":[{"type":"text","#,
        r#""text":"You've hit your Fable limit · resets Nov 20 at 2pm (Asia/Tokyo)"}]},"#,
        r#""apiError":"usage_limit_reached","error":"rate_limit","isApiErrorMessage":true,"apiErrorStatus":429}"#,
    );

    #[test]
    fn a_models_cap_in_the_account_window_wording_names_that_model() {
        let r = last_quota_refusal(FABLE_CAP).expect("a Fable refusal");
        assert_eq!(r.model, "fable");
        assert_eq!(r.window, Window::Week);
        assert_eq!(r.at, 1_794_617_401, "2026-11-14T00:50:01Z");
        assert!(r.applies_to(Some("fable-5-2")) && !r.applies_to(Some("opus-5-5")));
        let fast = FABLE_CAP.replace("Fable limit", "fast limit");
        assert_eq!(last_quota_refusal(&fast), None);
    }

    /// The credits texts of CLI 2.1.335 and later, as its templates
    /// word them: each refuses the request.
    #[test]
    fn the_newer_credits_texts_are_refusals() {
        let cases = [
            ("You're out of usage credits. See Usage in Settings", ""),
            ("You're out of usage credits · /usage-credits to buy more", ""),
            ("Fable 5 needs usage credits. See Usage in Settings", "fable-5"),
            ("Fable 5 needs usage credits, which your admin manages", "fable-5"),
            ("You've hit your monthly spend limit · /usage-credits to raise it", ""),
            ("You've hit your org's monthly spend limit · contact your admin to increase it", ""),
        ];
        for (text, model) in cases {
            let line = FABLE_CAP.replace("You've hit your Fable limit · resets Nov 20 at 2pm (Asia/Tokyo)", text);
            assert!(line.contains(text), "{text}");
            let r = last_quota_refusal(&line).unwrap_or_else(|| panic!("{text}"));
            assert_eq!(r.model, model, "{text}");
            assert_eq!(r.window, Window::Week, "{text}");
            assert!(!r.logged_out, "{text}");
        }
    }
}
