//! The login of a config directory, as the CLI keeps it: in the
//! keychain, or in `.credentials.json` where it has no keychain.
//!
//! The login is read and never refreshed.  A refresh from outside the
//! CLI invalidates the token the CLI holds, which logs the account out.

use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;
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

/// What is stored as a config directory's login.
pub enum Stored {
    Login(Login),
    /// In the file, with the keychain not readable: the CLI may hold
    /// another by now, in the keychain.
    Leftover(Login),
    /// Neither the keychain nor the file has one.
    Absent,
    /// Not known: the keychain did not answer, is locked or failed, or
    /// what is stored is cut short.  A login may be there.
    Unreadable,
}

impl Stored {
    pub fn login(self) -> Option<Login> {
        match self {
            Stored::Login(l) | Stored::Leftover(l) => Some(l),
            Stored::Absent | Stored::Unreadable => None,
        }
    }
}

/// What `text`, as the CLI stores it, holds.
pub fn parse_stored(text: &str) -> Stored {
    let Ok(v) = json::parse(text.trim()) else { return Stored::Unreadable };
    login_in(&v).map_or(Stored::Absent, Stored::Login)
}

fn login_in(v: &Value) -> Option<Login> {
    let oauth = v.get("claudeAiOauth")?;
    Some(Login {
        token: oauth.str_at("accessToken")?.to_string(),
        expires_at: oauth.get("expiresAt").and_then(Value::i64),
        tier: oauth.str_at("rateLimitTier").map(str::to_string),
    })
}

/// How long the keychain is given to answer one read: a locked one
/// asks on the screen and may never answer.
pub const KEYCHAIN_WITHIN: Duration = Duration::from_secs(20);

/// What `security` exits with when the keychain has no such item; a
/// locked keychain and every other failure have other codes.
const ITEM_NOT_FOUND: i32 = 44;

/// The login of one config directory: the keychain, given `within` to
/// answer, then the file the CLI writes where it has no keychain.
pub fn read_login_within(dir: &Path, home: &Path, within: Duration) -> Stored {
    let keychain = match crate::bounded::run(&mut keychain(dir, home), None, within) {
        Ok(o) if o.ok => parse_stored(&o.stdout),
        Ok(o) if o.code == Some(ITEM_NOT_FOUND) => Stored::Absent,
        Ok(_) | Err(_) => Stored::Unreadable,
    };
    match keychain {
        Stored::Absent => in_file(dir),
        // the CLI uses the file too when it cannot read the keychain
        Stored::Unreadable => in_file(dir).login().map_or(Stored::Unreadable, Stored::Leftover),
        Stored::Login(_) | Stored::Leftover(_) => keychain,
    }
}

fn keychain(dir: &Path, home: &Path) -> Command {
    let mut cmd = Command::new(program(Prog::Security));
    cmd.args(["find-generic-password", "-s", &keychain_service(dir, home), "-w"]);
    cmd
}

fn in_file(dir: &Path) -> Stored {
    match std::fs::read_to_string(dir.join(".credentials.json")) {
        Ok(text) => parse_stored(&text),
        Err(e) if e.kind() == ErrorKind::NotFound => Stored::Absent,
        Err(_) => Stored::Unreadable,
    }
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
        let login = parse_stored(text).login().expect("a login");
        assert_eq!(login.token, "tok");
        assert_eq!(login.tier.as_deref(), Some("default_claude_max_20x"));
        assert!(!login.expired(NOW), "one second left");
        assert!(login.expired(NOW + 1), "a token at its expiry is not sent");
        assert!(matches!(parse_stored(r#"{"mcpOAuth":{}}"#), Stored::Absent));
        assert!(matches!(parse_stored(&text[..40]), Stored::Unreadable), "cut short");
    }

    #[test]
    fn a_keychain_that_cannot_be_read_is_not_one_without_the_login() {
        let t = std::env::temp_dir().join(format!("usage-claude-stored-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        std::fs::create_dir_all(&t).unwrap();
        let read = |body: &str| {
            let at = t.join("security");
            std::fs::write(&at, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&at, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            // only the one that never answers takes this long
            let within = Duration::from_secs(if body.contains("sleep") { 1 } else { 20 });
            with_keychain(at, || read_login_within(&t, &t, within))
        };
        assert!(matches!(read("exit 44"), Stored::Absent));
        for (body, why) in [("exec sleep 60", "no answer"), ("exit 36", "locked"), ("kill -9 $$", "ended"), ("echo '{\"claudeAi'", "cut short")] {
            assert!(matches!(read(body), Stored::Unreadable), "{why}");
        }
        std::fs::write(t.join(".credentials.json"), r#"{"claudeAiOauth":{"accessToken":"tok"}}"#).unwrap();
        assert!(matches!(read("exit 44"), Stored::Login(l) if l.token == "tok"), "from the file");
        assert!(matches!(read("exit 36"), Stored::Leftover(l) if l.token == "tok"), "from the file, the keychain locked");
        let _ = std::fs::remove_dir_all(&t);
    }
}
