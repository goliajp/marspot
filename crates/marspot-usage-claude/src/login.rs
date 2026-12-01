//! The login of a config directory, as the CLI keeps it: in the
//! keychain, or in `.credentials.json` where it has no keychain.
//!
//! The login is read and never refreshed.  A refresh from outside the
//! CLI invalidates the token the CLI holds, which logs the account out.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use marspot_json::{self as json, Value};

use crate::seams::{Prog, program};

#[cfg(any(test, feature = "seams"))]
pub use crate::seams::with_keychain;

/// The keychain entry Claude Code keeps a config directory's login in.
pub fn keychain_service(dir: &Path, home: &Path) -> String {
    const BASE: &str = "Claude Code-credentials";
    if dir == home.join(".claude") {
        return BASE.into();
    }
    let digest = marspot_peer::control::sha256::hex_prefix(dir.to_string_lossy().as_bytes(), 8);
    format!("{BASE}-{digest}")
}

/// Not `Debug`: it holds the token, and nothing may print one.
pub struct Login {
    pub token: String,
    /// Unix milliseconds.
    pub expires_at: Option<i64>,
    pub tier: Option<String>,
}

impl Login {
    pub fn expired(&self, now: i64) -> bool {
        self.expires_at.is_some_and(|ms| ms / 1000 <= now)
    }
}

pub fn parse_login(text: &str) -> Option<Login> {
    let v = json::parse(text.trim()).ok()?;
    let oauth = v.get("claudeAiOauth")?;
    Some(Login {
        token: oauth.str_at("accessToken")?.to_string(),
        expires_at: oauth.get("expiresAt").and_then(Value::i64),
        tier: oauth.str_at("rateLimitTier").map(str::to_string),
    })
}

/// The login of one config directory: the keychain, then the file the
/// CLI writes where it has no keychain.
pub fn read_login(dir: &Path, home: &Path) -> Option<Login> {
    let out = keychain(dir, home).stdin(Stdio::null()).stderr(Stdio::null()).output().ok();
    let found = out.filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    login_of(found, dir)
}

/// [`read_login`], the keychain being given `within` to answer: a locked
/// one asks on the screen.
pub fn read_login_within(dir: &Path, home: &Path, within: Duration) -> Option<Login> {
    let out = crate::bounded::run(&mut keychain(dir, home), None, within).ok();
    login_of(out.filter(|o| o.ok).map(|o| o.stdout), dir)
}

fn keychain(dir: &Path, home: &Path) -> Command {
    let mut cmd = Command::new(program(Prog::Security));
    cmd.args(["find-generic-password", "-s", &keychain_service(dir, home), "-w"]);
    cmd
}

fn login_of(found: Option<String>, dir: &Path) -> Option<Login> {
    found
        .and_then(|t| parse_login(&t))
        .or_else(|| parse_login(&std::fs::read_to_string(dir.join(".credentials.json")).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_794_290_114;

    #[test]
    fn a_profiles_keychain_entry_is_named_after_a_digest_of_its_path() {
        let home = Path::new("/Users/x");
        assert_eq!(keychain_service(&home.join(".claude"), home), "Claude Code-credentials");
        // printf '%s' /Users/x/.claude-profile-2 | shasum -a 256
        //   73ef4ed71fd07226940bbd796f72b1088bd0f49ba944cc4afa4e9b7b6a89f641
        assert_eq!(keychain_service(&home.join(".claude-profile-2"), home), "Claude Code-credentials-73ef4ed7");
    }

    #[test]
    fn a_login_is_read_from_the_keychain_json() {
        let text = r#"{"claudeAiOauth":{"accessToken":"tok","refreshToken":"r","expiresAt":1794290115000,
            "scopes":["user:inference"],"subscriptionType":"max","rateLimitTier":"default_claude_max_20x"}}
"#;
        let login = parse_login(text).expect("a login");
        assert_eq!(login.token, "tok");
        assert_eq!(login.tier.as_deref(), Some("default_claude_max_20x"));
        assert!(!login.expired(NOW), "one second left");
        assert!(login.expired(NOW + 1), "a token at its expiry is not sent");
        assert!(parse_login(r#"{"mcpOAuth":{}}"#).is_none());
        assert!(parse_login("").is_none());
    }
}
