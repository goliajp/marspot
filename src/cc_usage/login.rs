//! When a person has to log an agent account in again, from the `login`
//! object of a usage feed row, and how urgently that is shown.
//!
//! Claude and Kimi logins have a date by which a person must log in;
//! renewals by the CLI do not move it.  Codex and Gemini logins carry
//! no such date: theirs is judged by how long the CLI has gone without
//! renewing them, and Codex's also by whether its last renewal was
//! refused.  The short-lived token every CLI renews by itself is never
//! what is shown.

use super::{parse_iso_utc, skip_string, str_field, top_level_value};

/// A login that ends within this long is shown as a warning.
pub const SOON_SECS: i64 = 3 * 86_400;
/// Within this long, or once it has ended, as a problem.
pub const URGENT_SECS: i64 = 86_400;
/// Codex: days without a renewal before a warning, and before a
/// problem.  Codex renews its login when its access token, good for
/// ten days, is about to end; three weeks without one means nobody has
/// used the account for that long, and how long its refresh token
/// lasts unused is not published.
pub const CODEX_IDLE_DAYS: (i64, i64) = (21, 28);
/// Gemini: Google drops a refresh token that has not been used for six
/// months.
pub const GEMINI_IDLE_DAYS: (i64, i64) = (150, 175);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginAgent {
    Claude,
    Codex,
    Gemini,
    Kimi,
}

impl LoginAgent {
    /// The agent of a feed account named so: `Claude 6`, `Kimi`.
    pub fn of_name(name: &str) -> Option<LoginAgent> {
        match name.split(' ').next()? {
            "Claude" => Some(LoginAgent::Claude),
            "Codex" => Some(LoginAgent::Codex),
            "Gemini" => Some(LoginAgent::Gemini),
            "Kimi" => Some(LoginAgent::Kimi),
            _ => None,
        }
    }

    /// The agent the shell plugin of that name drives.
    pub fn of_plugin(name: &str) -> Option<LoginAgent> {
        match name {
            "claudecode" => Some(LoginAgent::Claude),
            "codex" => Some(LoginAgent::Codex),
            "gemini" => Some(LoginAgent::Gemini),
            "kimi" => Some(LoginAgent::Kimi),
            _ => None,
        }
    }
}

/// What a feed row says of a login.  `None` is not known.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LoginFacts {
    /// Unix seconds by which a person has to log in again.
    pub expires_at: Option<i64>,
    /// Unix seconds the CLI last renewed the login.
    pub last_refresh: Option<i64>,
    pub logged_in: Option<bool>,
    /// The last attempt to read the account was refused for its login.
    pub refused: bool,
}

/// How urgently a login needs a person.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LoginTone {
    Soon = 1,
    Urgent = 2,
}

/// What a person is told about a login.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginSays {
    /// Log in again by this unix time.
    EndsAt(i64),
    Ended,
    /// The CLI has not renewed it for this many days.
    Idle(u32),
    LoggedOut,
    Refused,
}

/// What needs a person, and how soon; `None` when nothing does or
/// nothing is known.
pub fn judge(agent: LoginAgent, f: &LoginFacts, now: i64) -> Option<(LoginTone, LoginSays)> {
    if f.logged_in == Some(false) {
        return Some((LoginTone::Urgent, LoginSays::LoggedOut));
    }
    let idle = match agent {
        LoginAgent::Claude | LoginAgent::Kimi => {
            let at = f.expires_at?;
            return match at - now {
                left if left <= 0 => Some((LoginTone::Urgent, LoginSays::Ended)),
                left if left <= URGENT_SECS => Some((LoginTone::Urgent, LoginSays::EndsAt(at))),
                left if left <= SOON_SECS => Some((LoginTone::Soon, LoginSays::EndsAt(at))),
                _ => None,
            };
        }
        LoginAgent::Codex if f.refused => return Some((LoginTone::Urgent, LoginSays::Refused)),
        LoginAgent::Codex => CODEX_IDLE_DAYS,
        LoginAgent::Gemini => GEMINI_IDLE_DAYS,
    };
    let days = (now - f.last_refresh?).max(0) / 86_400;
    let says = LoginSays::Idle(u32::try_from(days).unwrap_or(u32::MAX));
    match days {
        d if d >= idle.1 => Some((LoginTone::Urgent, says)),
        d if d >= idle.0 => Some((LoginTone::Soon, says)),
        _ => None,
    }
}

/// What a person is told, in the language in force: `who` names the
/// account in a notice and is empty on the account's own card.  Times
/// are local.
pub fn sentence(who: &str, says: LoginSays) -> String {
    use crate::ui::strings::{text, Arg, LoginNote, MonthDayTime};
    let note = match says {
        LoginSays::EndsAt(at) => {
            let (month, day, hour, minute) = super::local_mdhm(at);
            LoginNote::EndsAt(MonthDayTime { month, day, hour, minute })
        }
        LoginSays::Ended => LoginNote::Ended,
        LoginSays::Idle(days) => LoginNote::Idle(days),
        LoginSays::LoggedOut => LoginNote::Out,
        LoginSays::Refused => LoginNote::Refused,
    };
    text(Arg::Login { who, note })
}

/// Whether the facts settle that the login needs nobody: `false` also
/// for a login nothing is known of, such as one whose file was caught
/// half written.
pub fn known_fine(agent: LoginAgent, f: &LoginFacts, now: i64) -> bool {
    let known = match agent {
        LoginAgent::Claude | LoginAgent::Kimi => f.expires_at.is_some(),
        LoginAgent::Codex => f.refused || f.last_refresh.is_some(),
        LoginAgent::Gemini => f.last_refresh.is_some(),
    };
    known && f.logged_in != Some(false) && judge(agent, f, now).is_none()
}

/// A login that needs a person takes the account card's chip and its
/// address line, in the tone of how soon.
pub fn mark_card(card: &mut crate::ui::components::cc_usage_modal::CcUsageAccountRender, f: &LoginFacts, now: i64) {
    let Some((tone, says)) = LoginAgent::of_name(&card.name).and_then(|agent| judge(agent, f, now)) else {
        return;
    };
    mark_with(card, tone, sentence("", says));
}

/// The chip goes to the login only when it is at least as urgent as
/// what the chip says already: a limit in red stays red beside a login
/// that is only ending soon.  The address line tells of the login either
/// way.
pub fn mark_with(card: &mut crate::ui::components::cc_usage_modal::CcUsageAccountRender, tone: LoginTone, note: String) {
    if tone as u8 >= card.status_severity {
        card.status_label = crate::ui::strings::t(crate::ui::strings::Msg::StatusLogin).to_string();
        card.status_severity = tone as u8;
    }
    card.note = note;
    card.note_severity = tone as u8;
}

/// The object `key` of `obj` holds, cut at its own closing brace.
fn object_at<'a>(obj: &'a str, key: &str) -> Option<&'a str> {
    let v = top_level_value(obj, key)?;
    let b = v.as_bytes();
    if b.first() != Some(&b'{') {
        return None;
    }
    let (mut depth, mut i) = (0i32, 0usize);
    while i < b.len() {
        match b[i] {
            b'"' => {
                i = skip_string(b, i);
                continue;
            }
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&v[..=i]);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The login facts of one feed account object; all unknown for a row
/// without a `login` object.
pub fn of_row(obj: &str) -> LoginFacts {
    let refused = object_at(obj, "collection").and_then(|c| str_field(c, "status")).as_deref() == Some("auth_failed");
    let Some(login) = object_at(obj, "login") else {
        return LoginFacts { refused, ..LoginFacts::default() };
    };
    let logged_in = top_level_value(login, "logged_in").and_then(|v| match v {
        v if v.starts_with("true") => Some(true),
        v if v.starts_with("false") => Some(false),
        _ => None,
    });
    LoginFacts {
        expires_at: str_field(login, "expires_at").and_then(parse_iso_utc),
        last_refresh: str_field(login, "last_refresh").and_then(parse_iso_utc),
        logged_in,
        refused,
    }
}

#[cfg(test)]
#[path = "login_tests.rs"]
mod tests;
