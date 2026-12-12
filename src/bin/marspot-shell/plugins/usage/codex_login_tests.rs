//! Codex's login read with not knowing kept apart from logged out.

use marspot_term::test_env::TempDir;

use super::fixture::{log_in, log_out};
use super::*;

#[test]
fn codex_login_tells_unreadable_apart_from_logged_out() {
    let dir = TempDir::new("codex-login-kinds");
    let home = dir.join("codex-home");
    std::fs::create_dir_all(&home).unwrap();
    assert_eq!(codex_login(&home), CodexLogin::Out, "no login file");
    log_in(Agent::Codex, &home, "acct-1");
    assert_eq!(codex_login(&home), CodexLogin::Id("acct-1".into()));
    std::fs::write(home.join("auth.json"), r#"{"tokens":{"refresh_tok"#).unwrap();
    assert_eq!(codex_login(&home), CodexLogin::Unread, "a file cut off mid-rewrite");
    std::fs::write(home.join("auth.json"), r#"{"OPENAI_API_KEY":"none"}"#).unwrap();
    assert_eq!(codex_login(&home), CodexLogin::NoId, "a key names no account");
    log_out(Agent::Codex, &home);
    assert_eq!(codex_login(&home), CodexLogin::Out);
}
