//! Who a kimi home is logged in as: the account `/me` names, and the
//! login its token file holds, so a number logged in to another account
//! keeps nothing read of the last one.

use std::collections::HashMap;
use std::path::Path;

use marspot_peer::json;

use super::super::feed::Account;

/// What a `/me` body calls the account: its address, or else its
/// nickname.
pub(in crate::plugins::usage) fn parse_label(body: &str) -> Option<String> {
    let v = json::parse(body).ok()?;
    v.str_at("user_id").filter(|id| !id.is_empty())?;
    let field = |key: &str| v.str_at(key).filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control));
    field("email").or(field("nickname")).map(str::to_string)
}

/// The account's id in a `/me` body.
pub(in crate::plugins::usage) fn parse_user_id(body: &str) -> Option<String> {
    let v = json::parse(body).ok()?;
    let id = v.str_at("user_id").filter(|id| !id.is_empty() && id.len() <= 128 && !id.chars().any(char::is_control))?;
    Some(id.to_string())
}

/// Notes whose login home `name`'s token `file` holds, by its refresh
/// token's subject.  True, with `name`'s row taken out of `held`, when
/// it is another login than the one read last: the row's numbers,
/// address and id were the other account's.  A file without a subject
/// says nothing either way.
pub(in crate::plugins::usage) fn relogged(subjects: &mut HashMap<String, String>, held: &mut Vec<Account>, name: &str, file: &Path) -> bool {
    let Some(subject) = super::super::login_read::kimi_subject(file) else { return false };
    let other = subjects.insert(name.to_string(), subject.clone()).is_some_and(|was| was != subject);
    if other {
        held.retain(|a| a.name != name);
    }
    other
}
