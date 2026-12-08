//! Read only the turns needed for open mail, without a whole-thread response.

use std::collections::HashSet;
use std::path::Path;
use std::time::Instant;

use marspot_peer::json::{Value, obj};
use marspot_peer::rpc::RpcError;

use super::{Worker, client_ids};

/// Turns a page; each comes with all its items.
pub(super) const PAGE_TURNS: i64 = 4;

impl Worker {
    /// The turns that took up any of `open`, or are one of `ids`, newest
    /// first, looked for in at most `pages` pages of `PAGE_TURNS`.
    pub(super) fn turns_with_mail(&mut self, sid: u64, home: &Path, thread: &str, open: &[Value], ids: &[String], pages: usize) -> Result<Vec<Value>, RpcError> {
        let mut wanted: HashSet<&str> = open.iter().filter_map(|m| m.str_at("id")).collect();
        let mut turn_ids: HashSet<&str> = ids.iter().map(String::as_str).collect();
        let mut matched = Vec::new();
        let mut params = obj([("threadId", thread.into()), ("limit", PAGE_TURNS.into()), ("itemsView", "full".into())]);
        for _ in 0..pages {
            if wanted.is_empty() && turn_ids.is_empty() {
                break;
            }
            self.take_ends();
            self.releases_due(Instant::now());
            if self.moving(sid) {
                return Err(RpcError::Protocol("thread is moving".into()));
            }
            let page = self.call(home, "thread/turns/list", params.clone())?;
            let Some(Value::Arr(turns)) = page.get("data") else {
                return Err(RpcError::Protocol("missing turn list".into()));
            };
            for turn in turns {
                let before = wanted.len();
                for id in client_ids(turn) { wanted.remove(id.as_str()); }
                let named = turn.str_at("id").is_some_and(|t| turn_ids.remove(t));
                if wanted.len() < before || named { matched.push(turn.clone()); }
            }
            let Some(next) = page.str_at("nextCursor") else { break };
            if params.str_at("cursor") == Some(next) {
                return Err(RpcError::Protocol("turn cursor did not advance".into()));
            }
            params.set("cursor", next.into());
        }
        Ok(matched)
    }
}
