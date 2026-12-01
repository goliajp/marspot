//! Where Claude accounts are logged in: `~/.claude-profile-N` and the
//! default `~/.claude`, and the account each config names.

use std::path::{Path, PathBuf};

/// One config directory and the account logged in there.
#[derive(Debug, PartialEq)]
pub struct ConfigDir {
    pub name: String,
    /// `N` of `.claude-profile-N`; 0 for the default directory.
    pub profile: u8,
    pub path: PathBuf,
    pub email: String,
    /// `oauthAccount.accountUuid` of its config.
    pub account_id: Option<String>,
}

/// The `N` of every `.claude-profile-N` directory under `home`, in
/// order.
pub fn discover_profiles_in(home: &Path) -> Vec<u8> {
    let Ok(rd) = std::fs::read_dir(home) else {
        return Vec::new();
    };
    let mut nums: Vec<u8> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().to_str()?.strip_prefix(".claude-profile-")?.parse::<u8>().ok())
        .collect();
    marspot_sort::all(&mut nums);
    nums
}

/// The address of `oauthAccount` in a CLI config's text.
pub fn email_in_text(body: &str) -> Option<String> {
    let at = body.find("\"oauthAccount\"")?;
    // the file is pretty-printed, with a space after each colon
    let rest = &body[at..];
    let key = rest.find("\"emailAddress\"")? + "\"emailAddress\"".len();
    let open = key + rest[key..].find('"')? + 1;
    let close = open + rest[open..].find('"')?;
    Some(rest[open..close].to_string())
}

/// Every logged-in config directory under `home`, one per account.  A
/// numbered profile comes before `~/.claude`, so an account logged in
/// at both is named after the profile.
pub fn config_dirs(home: &Path) -> Vec<ConfigDir> {
    let mut out: Vec<ConfigDir> = Vec::new();
    let mut add = |name: String, profile: u8, path: PathBuf, (email, account_id): (String, Option<String>)| {
        if !out.iter().any(|d| d.email == email) {
            out.push(ConfigDir { name, profile, path, email, account_id });
        }
    };
    for n in discover_profiles_in(home) {
        let path = home.join(format!(".claude-profile-{n}"));
        if let Some(who) = identity(&path.join(".claude.json")) {
            add(format!("Claude {n}"), n, path, who);
        }
    }
    let default = home.join(".claude");
    // without CLAUDE_CONFIG_DIR the CLI keeps this file beside the
    // directory, not in it
    let who = identity(&default.join(".claude.json")).or_else(|| identity(&home.join(".claude.json")));
    if let Some(who) = who.filter(|_| default.is_dir()) {
        add("Claude".into(), 0, default, who);
    }
    out
}

/// The address and the account's id in a CLI config, read once.
fn identity(config: &Path) -> Option<(String, Option<String>)> {
    let body = std::fs::read_to_string(config).ok()?;
    let email = email_in_text(&body)?;
    Some((email, account_id_in(&body)))
}

/// `oauthAccount.accountUuid` in a CLI config's text, looked for only
/// inside that object, which holds no nested one.
pub fn account_id_in(body: &str) -> Option<String> {
    let at = body.find("\"oauthAccount\"")?;
    let object = &body[at..at + body[at..].find('}')?];
    let key = object.find("\"accountUuid\"")? + "\"accountUuid\"".len();
    let value = object[key..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let id = &value[..value.find('"')?];
    (!id.is_empty()).then(|| id.to_string())
}
