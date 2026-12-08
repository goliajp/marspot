//! Read only the turns needed for open mail, without a whole-thread response.

use std::collections::HashSet;
use std::path::Path;
use std::time::Instant;

use marspot_peer::json::{Value, obj};
use marspot_peer::rpc::RpcError;

use super::{Worker, client_ids};

impl Worker {
    pub(super) fn turns_with_mail(&mut self, sid: u64, home: &Path, thread: &str, open: &[Value]) -> Result<Vec<Value>, RpcError> {
        let mut wanted: HashSet<&str> = open.iter().filter_map(|m| m.str_at("id")).collect();
        let mut matched = Vec::new();
        let mut params = obj([("threadId", thread.into()), ("limit", 4i64.into()), ("itemsView", "full".into())]);
        while !wanted.is_empty() {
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
                if wanted.len() < before { matched.push(turn.clone()); }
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
