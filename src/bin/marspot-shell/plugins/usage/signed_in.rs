//! Whether someone is logged in to an agent's account, and who, as its
//! own CLI's files in the account's directory say; for claude also the
//! keychain entry the CLI keeps the login in, given at most two seconds
//! per profile to answer.
//!
//! Read again at every question: a login made a moment ago counts at
//! once.  No token is kept or returned.

use std::path::Path;

use marspot_peer::json::Value;

use super::super::kimi::credentials;
use crate::plugins::handoff::Agent;
use crate::plugins::{claudecode, codex, gemini, kimi};

/// Who is logged in to `agent`'s account at `home`: the id or address
/// its login names, empty where it names none; `None` when nobody is.
pub(in crate::plugins) fn who(agent: Agent, home: &Path) -> Option<String> {
    match agent {
        Agent::Claude => {
            // the address is written before the login is finished
            let user = home.parent().unwrap_or(home);
            claudecode::email_in(&home.join(".claude.json")).filter(|_| claudecode::login_stored(home, user) != Some(false))
        }
        Agent::Codex => {
            let login = super::codex(home, 0);
            (login.logged_in == Some(true)).then(|| codex::account_id_of(home).unwrap_or_default())
        }
        Agent::Kimi => kimi_login(home),
        Agent::Gemini => gemini_login(&gemini::config_dir(home)),
    }
}

/// What codex's files at an account's directory say of its login, with
/// not being able to tell kept apart from nobody being logged in.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::plugins) enum CodexLogin {
    /// Nobody: no login file, or one holding no login.
    Out,
    /// The account id the login names.
    Id(String),
    /// Logged in, but no account id can be read (a key, or a file
    /// rewritten between the two reads).
    NoId,
    /// The login file is there but cannot be read, as while it is rewritten.
    Unread,
}

/// Codex's login at `home`, as `CodexLogin` tells it.
pub(in crate::plugins) fn codex_login(home: &Path) -> CodexLogin {
    match super::codex(home, 0).logged_in {
        Some(false) => CodexLogin::Out,
        Some(true) => codex::account_id_of(home).map_or(CodexLogin::NoId, CodexLogin::Id),
        None => CodexLogin::Unread,
    }
}

/// Kimi's own login, else a key written in its config for a provider.
fn kimi_login(home: &Path) -> Option<String> {
    let file = credentials(home, kimi::managed(home).oauth_key.as_deref());
    if super::kimi(&file, 0).logged_in == Some(true) {
        return Some(super::kimi_subject(&file).unwrap_or_default());
    }
    kimi::has_key(home).then(String::new)
}

/// Gemini's login file; without one, a key or Vertex chosen in its
/// settings, or its own record of the Google account in use.  The
/// settings may be shared by every profile, so a Google login they name
/// says nothing of this one.
fn gemini_login(config: &Path) -> Option<String> {
    let active = || {
        let own = config.join("google_accounts.json");
        let own = std::fs::symlink_metadata(&own).is_ok_and(|m| m.is_file()).then_some(own)?;
        super::read_json(&own)?.str_at("active").filter(|a| !a.is_empty()).map(str::to_string)
    };
    match super::gemini(config, 0).logged_in {
        Some(true) => Some(active().unwrap_or_default()),
        Some(false) => None,
        None => {
            // the profiles share one settings file through a link: read where it points
            let settings = std::fs::canonicalize(config.join("settings.json")).ok().and_then(|f| super::read_json(&f));
            let chosen = settings.as_ref().and_then(|s| s.at(&["security", "auth", "selectedType"]).or_else(|| s.get("selectedAuthType")));
            if chosen.and_then(Value::str).is_some_and(|t| KEYED.contains(&t)) { Some(String::new()) } else { active() }
        }
    }
}

/// The ways to log in to gemini that need no Google login of the profile's own.
const KEYED: [&str; 2] = ["gemini-api-key", "vertex-ai"];

/// Logins as the CLIs write them, for tests; no token in them is one.
#[cfg(test)]
pub(in crate::plugins) mod fixture {
    use super::*;

    /// `who` logs in to `agent`'s account at `home`.
    pub(in crate::plugins) fn log_in(agent: Agent, home: &Path, who: &str) {
        let put = |file: std::path::PathBuf, text: String| {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        };
        match agent {
            Agent::Claude => {
                put(home.join(".claude.json"), format!("{{\n  \"oauthAccount\": {{\n    \"accountUuid\": \"id-{who}\",\n    \"emailAddress\": \"{who}\"\n  }}\n}}\n"));
                put(home.join(".credentials.json"), r#"{"claudeAiOauth":{"accessToken":"none","expiresAt":1}}"#.into());
            }
            Agent::Codex => put(home.join("auth.json"), format!(r#"{{"tokens":{{"refresh_token":"none","account_id":"{who}"}}}}"#)),
            Agent::Kimi => {
                put(home.join("credentials/kimi-code.json"), format!(r#"{{"access_token":"none","refresh_token":"x.{}.x","expires_at":1}}"#, claims_of(who)));
            }
            Agent::Gemini => {
                let dir = gemini::config_dir(home);
                put(dir.join("oauth_creds.json"), r#"{"refresh_token":"none"}"#.into());
                put(dir.join("google_accounts.json"), format!(r#"{{"active":"{who}","old":[]}}"#));
            }
        }
    }

    /// A JWT's claims naming `who`, without padding.
    fn claims_of(who: &str) -> String {
        const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let text = format!(r#"{{"sub":"{who}"}}"#);
        let sextets = |c: &[u8]| {
            let n = c.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - c.len()));
            (0..=c.len()).map(move |i| char::from(ABC[(n >> (18 - 6 * i)) as usize & 63]))
        };
        text.as_bytes().chunks(3).flat_map(sextets).collect()
    }

    /// Whoever is logged in to `agent`'s account at `home` logs out.
    pub(in crate::plugins) fn log_out(agent: Agent, home: &Path) {
        let file = match agent {
            Agent::Claude => home.join(".claude.json"),
            Agent::Codex => home.join("auth.json"),
            Agent::Kimi => home.join("credentials/kimi-code.json"),
            Agent::Gemini => gemini::config_dir(home).join("oauth_creds.json"),
        };
        std::fs::write(file, "{}").unwrap();
    }
}

#[cfg(test)]
#[path = "signed_in_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "codex_login_tests.rs"]
mod codex_login_tests;
