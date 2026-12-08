//! Each agent's login dates, read from where its CLI keeps them.  A
//! token read here to find when it ends is dropped at once; nothing of
//! it is kept, logged or written.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant, UNIX_EPOCH};

use marspot_peer::json::{self, Value};
use marspot_term::lx_info;

use super::jwt;
use super::login::Login;
use crate::plugins::plain_file;

#[path = "signed_in.rs"]
pub(in crate::plugins) mod signed_in;

/// Larger than any login file a CLI writes.
const MAX_FILE: u64 = 64 * 1024;
/// `claude auth status` is asked at most this often per account.
pub(super) const CLAUDE_EVERY_SECS: i64 = 3_600;
/// How long one `claude auth status` may take, and all of them in one
/// pass together.
pub(super) const CLAUDE_WITHIN: Duration = Duration::from_secs(20);

pub(super) fn read_json(file: &Path) -> Option<Value> {
    let (bytes, _) = plain_file::read(file, MAX_FILE)?;
    json::parse(std::str::from_utf8(&bytes).ok()?.trim()).ok()
}

/// When the CLI last wrote `file`, which it does on each renewal.
fn written(file: &Path) -> Option<i64> {
    let at = std::fs::metadata(file).ok()?.modified().ok()?;
    Some(at.duration_since(UNIX_EPOCH).ok()?.as_secs() as i64)
}

fn non_empty<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.str_at(key).filter(|s| !s.is_empty())
}

/// What a login file says, or that there is none: `missing` is what
/// no file means for that agent.
fn of_file(file: &Path, now: i64, missing: Option<bool>, read: impl FnOnce(&Value) -> Login) -> Login {
    let login = match read_json(file) {
        Some(v) => read(&v),
        None if !file.exists() => Login { logged_in: missing, ..Login::default() },
        None => Login::default(),
    };
    Login { read_at: Some(now), ..login }
}

/// Kimi: `credentials/<slot>.json`.  The refresh token is a JWT whose
/// `exp` is when a person has to log in again.
pub(super) fn kimi(file: &Path, now: i64) -> Login {
    of_file(file, now, Some(false), |v| Login {
        expires_at: non_empty(v, "refresh_token").and_then(jwt::exp),
        // kimi writes 0 for a login that was signed out
        access_expires_at: v.get("expires_at").and_then(Value::i64).filter(|t| *t > 0),
        last_refresh: written(file),
        logged_in: Some(non_empty(v, "refresh_token").is_some()),
        ..Login::default()
    })
}

/// The id of the user whose kimi login `file` holds.
pub(super) fn kimi_subject(file: &Path) -> Option<String> {
    jwt::subject(non_empty(&read_json(file)?, "refresh_token")?)
}

/// Codex: `auth.json` of the home.  Its refresh token carries no date.
pub(super) fn codex(home: &Path, now: i64) -> Login {
    of_file(&home.join("auth.json"), now, Some(false), |v| {
        let tokens = v.get("tokens").filter(|t| **t != Value::Null);
        let renews = tokens.is_some_and(|t| non_empty(t, "refresh_token").is_some());
        Login {
            access_expires_at: tokens.and_then(|t| non_empty(t, "access_token")).and_then(jwt::exp),
            last_refresh: non_empty(v, "last_refresh").and_then(super::iso_time::unix_of),
            logged_in: Some(renews || non_empty(v, "OPENAI_API_KEY").is_some()),
            ..Login::default()
        }
    })
}

/// Gemini: `oauth_creds.json` in the home's `.gemini`.  Without one the
/// login may be in the keychain, so no file is not known to be no login.
pub(super) fn gemini(config_dir: &Path, now: i64) -> Login {
    let file = config_dir.join("oauth_creds.json");
    of_file(&file, now, None, |v| Login {
        access_expires_at: v.get("expiry_date").and_then(Value::i64).map(|ms| ms / 1000),
        last_refresh: written(&file),
        logged_in: Some(non_empty(v, "refresh_token").is_some()),
        ..Login::default()
    })
}

/// The `claude` command on `path`, or where its installer puts it,
/// which the PATH of an app opened from Finder does not include.
pub(super) fn claude_cli(path: Option<&OsStr>, home: &Path) -> Option<PathBuf> {
    let on_path = path.into_iter().flat_map(std::env::split_paths).map(|d| d.join("claude"));
    on_path.chain([home.join(".local/bin/claude")]).find(|p| p.is_file())
}

/// `loginExpiresAt` and `loggedIn` of `claude auth status --json`.
pub(super) fn parse_claude_status(text: &str) -> Option<(Option<i64>, Option<bool>)> {
    let v = json::parse(text.trim()).ok()?;
    let expires = match v.get("loginExpiresAt") {
        Some(Value::Str(s)) => super::iso_time::unix_of(s),
        // a number is milliseconds
        Some(Value::Num(n)) => Some(*n as i64 / 1000),
        _ => None,
    };
    Some((expires, v.get("loggedIn").and_then(Value::bool)))
}

/// Ask the CLI about the login of config directory `dir`, waiting at
/// most `within`.
fn claude_status(bin: &Path, dir: &Path, home: &Path, within: Duration) -> Option<(Option<i64>, Option<bool>)> {
    let mut cmd = Command::new(bin);
    cmd.args(["auth", "status", "--json"]);
    // the default directory is the one the CLI picks with no variable;
    // one inherited from the shell's own environment would name another
    if dir == home.join(".claude") {
        cmd.env_remove("CLAUDE_CONFIG_DIR");
    } else {
        cmd.env("CLAUDE_CONFIG_DIR", dir);
    }
    // a key or token in the shell's own environment would log every
    // directory in: only what the directory keeps is asked about
    for var in ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "CLAUDE_CODE_OAUTH_TOKEN"] {
        cmd.env_remove(var);
    }
    // a logged-out account may exit non-zero and still answer
    let out = crate::bounded::run(&mut cmd, None, within).ok()?;
    parse_claude_status(&out.stdout)
}

/// Whether the CLI at `bin` said within the hour that config directory
/// `dir` is logged in, which with no login stored is by an API key the
/// directory keeps.  Asked as [`claude`] asks, at most once an hour,
/// and said in the log once per answer.
pub(super) fn claude_logged_in(bin: Option<&Path>, dir: &Path, home: &Path, name: &str, login: &mut Login, now: i64) -> bool {
    claude(bin, dir, home, name, login, now, Instant::now() + CLAUDE_WITHIN);
    let yes = login.logged_in == Some(true) && login.read_at.is_some_and(|at| now - at < CLAUDE_EVERY_SECS);
    if yes {
        let mut told = TOLD.lock().unwrap_or_else(|p| p.into_inner());
        if told.get_or_insert_with(HashMap::new).insert(dir.to_path_buf(), login.read_at) != Some(login.read_at) {
            lx_info!("usage.auth.no_stored_login", "logged in without a stored login; not closed", account = name.to_string());
        }
    }
    yes
}

/// The answer each config directory was last said in the log for.
static TOLD: Mutex<Option<HashMap<PathBuf, Option<i64>>>> = Mutex::new(None);

/// When each config directory was last asked, answered or not.
static ASKED: Mutex<Option<HashMap<PathBuf, i64>>> = Mutex::new(None);

/// Claude: when its login limit was read over an hour ago, ask the
/// CLI again.  `bin` is the CLI to ask; with none, nothing is.  Nothing
/// is asked once the pass's `until` has come, and no call outlasts it:
/// an account not asked is due again on the next pass.
pub(super) fn claude(bin: Option<&Path>, dir: &Path, home: &Path, name: &str, login: &mut Login, now: i64, until: Instant) {
    let due = |at: Option<i64>| at.is_none_or(|at| now - at >= CLAUDE_EVERY_SECS);
    let Some(bin) = bin.filter(|_| due(login.read_at)) else { return };
    let within = until.saturating_duration_since(Instant::now()).min(CLAUDE_WITHIN);
    if within.is_zero() {
        return;
    }
    {
        let mut asked = ASKED.lock().unwrap_or_else(|p| p.into_inner());
        let asked = asked.get_or_insert_with(HashMap::new);
        if !due(asked.get(dir).copied()) {
            return;
        }
        asked.insert(dir.to_path_buf(), now);
    }
    let Some((expires, logged_in)) = claude_status(bin, dir, home, within) else { return };
    if expires != login.expires_at {
        // the date and no more: the hour says nothing worth keeping
        let day = expires.map_or_else(|| "none".to_string(), |t| super::feed::iso_utc(t)[..10].to_string());
        lx_info!("usage.login.read", "claude login limit", account = name.to_string(), expires = day);
    }
    (login.expires_at, login.logged_in, login.read_at) = (expires, logged_in, Some(now));
}
