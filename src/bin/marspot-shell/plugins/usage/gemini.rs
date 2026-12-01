//! Gemini accounts in the feeds: one row per gemini home, and no
//! numbers.  gemini has no usage endpoint marspot reads, so every row
//! says nothing was collected rather than a figure nobody measured.

use std::path::Path;

use super::feed::Account;
use super::login_read;
use crate::plugins::gemini::{config_dir, profile_dirs_in};

/// One account per numbered profile; the default home only when there
/// is none and gemini has made its directory there.  Each carries what
/// its login file says of the login.
pub(super) fn accounts(home: &Path, now: i64) -> Vec<Account> {
    let numbered = profile_dirs_in(home);
    let account = |name: String, root: &Path| Account { name, login: login_read::gemini(&config_dir(root), now), ..Account::default() };
    if numbered.is_empty() {
        return config_dir(home).is_dir().then(|| account("Gemini".into(), home)).into_iter().collect();
    }
    numbered.into_iter().map(|(n, root)| account(format!("Gemini {n}"), &root)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_home_is_a_row_with_nothing_read() {
        let dir = marspot_term::test_env::TempDir::new("usage-gemini");
        let home = dir.path();
        assert!(accounts(home, 1_794_290_114).is_empty(), "no gemini here");
        std::fs::create_dir_all(home.join(".gemini")).unwrap();
        let names = |v: Vec<Account>| v.into_iter().map(|a| a.name).collect::<Vec<_>>();
        assert_eq!(names(accounts(home, 1_794_290_114)), ["Gemini"]);
        for n in [2, 1] {
            std::fs::create_dir_all(home.join(format!(".gemini-profile-{n}"))).unwrap();
        }
        assert_eq!(names(accounts(home, 1_794_290_114)), ["Gemini 1", "Gemini 2"]);

        let body = super::super::feed::render_rows(accounts(home, 1_794_290_114).iter(), 1_794_290_114);
        let v = marspot_peer::json::parse(&body).unwrap();
        let row = &v.get("accounts").unwrap().arr()[0];
        assert_eq!(row.str_at("status"), Some("unknown"));
        assert_eq!(row.at(&["collection", "status"]).and_then(|s| s.str()), Some("not_collected"));
        assert_eq!(row.get("profile").and_then(|p| p.i64()), Some(1));
        for key in ["utilization_5h", "utilization_7d", "credits", "stored_resets", "collected_at", "next_read_at", "account_id"] {
            assert_eq!(row.get(key), Some(&marspot_peer::json::Value::Null), "{key}");
        }
    }
}
