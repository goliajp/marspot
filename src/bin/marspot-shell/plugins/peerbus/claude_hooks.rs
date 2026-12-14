//! The Claude Code hooks that let a Claude session address peers by
//! marspot pane name (`marspot_peer::claude_hook`), kept in every
//! Claude Code settings file the way the status-line hook is.
//!
//! Three entries, all ours and nobody else's: before `SendMessage`,
//! after `ListAgents` and `SendMessage` (the pane names, and where the
//! pane's messages stand), and at the end of each turn (`Stop`), which
//! tells the message process the turn ended and with what text.  Every other entry, and the rest of the file, is
//! left as it was, value for value.  The file is written in the form
//! Claude Code itself writes (`JSON.stringify(…, null, 2)`): one
//! already in that form changes in nothing but our entries, and a
//! hand-formatted one is laid out the way Claude Code would lay it out
//! on its own next save.  A file that does not parse is never written.
//! Once marspot-peer is gone the entries are taken out again the same
//! way, since each would run a program that is no longer there.

use std::path::{Path, PathBuf};

use marspot_peer::json::{self, Value, obj};
use marspot_term::lx_info;

impl super::worker::Worker {
    /// Logged when the outcome changes, not on every look: a file left
    /// alone says so again each pass.
    pub(super) fn reconcile_hooks(&mut self) {
        // before the hooks: theirs in a file tell it an earlier pass was there
        let (mut notes, cleared) = super::claude_inbound::reconcile();
        notes.extend(reconcile(&cleared));
        notes.extend(super::codex_config::reconcile());
        notes.extend(super::codex_locks::reconcile());
        notes.extend(super::gemini_config::reconcile());
        notes.extend(super::kimi_config::reconcile());
        notes.extend(super::claude_mcp::reconcile());
        if notes == self.hook_notes {
            return;
        }
        for note in &notes {
            lx_info!("peerbus.claude_hooks", note);
        }
        self.hook_notes = notes;
    }
}

/// Every file a reconcile reads and may write, each agent's and the
/// skill's, for the watch that notes somebody else writing one.
pub(super) fn config_files() -> Vec<PathBuf> {
    let mut files = crate::plugins::claudecode::cc_settings_files();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        files.extend(super::codex_config::config_files(&home));
        files.extend(super::gemini_config::settings_files(&home));
        files.extend(super::kimi_config::homes(&home).iter().flat_map(|d| [d.join("mcp.json"), d.join("config.toml")]));
    }
    files.extend(crate::plugins::skills::files());
    // installing or removing either madcawl program adds or takes out
    // its entries and starts or ends its host; the watch sees that only
    // while ~/.local/bin exists, which it does wherever install-local
    // put marspot-peer, and otherwise the next minute's config pass
    // picks it up
    files.extend(super::mcp_servers::madcawl_paths());
    files
}

/// The hook entries: event, the tool it matches (none for `Stop` and
/// `UserPromptSubmit`, whose report of a turn's start lets go what was
/// held for the pane).
pub(super) const HOOKS: &[(&str, &str)] = &[("PreToolUse", "SendMessage"), ("PostToolUse", "ListAgents|SendMessage"), ("Stop", ""), ("UserPromptSubmit", "")];

/// Install or repoint the hooks in every settings file, or take them
/// out while marspot-peer is not installed.  Hooks go only into the
/// files of `cleared`, those the key pass has settled.  Returns lines
/// worth logging.
fn reconcile(cleared: &[PathBuf]) -> Vec<String> {
    // a sandbox shares the developer's HOME, and these are the
    // developer's own settings
    if std::env::var_os("MARSPOT_DEV_SANDBOX").is_some() {
        return Vec::new();
    }
    let command = super::inbox::peer_bin().map(|bin| command_of(&bin));
    let mut notes = Vec::new();
    if command.is_none() {
        notes.push("marspot-peer is not installed; no Claude Code hooks".to_string());
    }
    for path in crate::plugins::claudecode::cc_settings_files() {
        let note = match &command {
            Some(_) if !cleared.contains(&path) => None,
            Some(command) => reconcile_file(&path, command),
            None => remove_from_file(&path),
        };
        if let Some(note) = note {
            notes.push(format!("{}: {note}", path.display()));
        }
    }
    notes
}

/// What marspot's hooks run, None while marspot-peer is not installed.
pub(crate) fn our_command() -> Option<String> {
    super::inbox::peer_bin().map(|bin| command_of(&bin))
}

/// marspot's hook entries, running `command`, added to the settings
/// `v`, for a file a Claude session reads in place of the account's
/// own.  `v` is an object whose `hooks`, if any, is an object of arrays.
pub(crate) fn add_ours(v: &mut Value, command: &str) {
    with_hooks(v, HOOKS, command);
}

/// What the hooks run.
pub(super) fn command_of(bin: &Path) -> String {
    format!("{} claude-hook", crate::plugins::claudecode::sh_quote(&bin.to_string_lossy()))
}

pub(super) fn reconcile_file(path: &Path, command: &str) -> Option<String> {
    edit_file(path, true, |v| with_hooks(v, HOOKS, command), "pane-name hooks installed")
}

/// Our entries taken out of the file at `path`, nothing else changed.
fn remove_from_file(path: &Path) -> Option<String> {
    edit_file(path, false, without_hooks, "pane-name hooks removed")
}

/// `edit` applied to the settings at `path`, and the file written when
/// it changed anything; `create`: a missing file counts as an empty one.
fn edit_file(path: &Path, create: bool, edit: impl FnOnce(&mut Value) -> bool, done: &str) -> Option<String> {
    let read = match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        // a config dir with no settings file yet, as after a fresh
        // install of Claude Code: the hooks start one
        Err(e) if create && e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return None,
    };
    let text = read.clone().unwrap_or_else(|| "{}\n".to_string());
    let mut v = json::parse(&text).ok()?;
    // another program's file: the edits touch objects only
    let hooks_fit = v.get("hooks").is_none_or(|h| {
        matches!(h, Value::Obj(_)) && HOOKS.iter().all(|(event, _)| h.get(event).is_none_or(|l| matches!(l, Value::Arr(_))))
    });
    if !matches!(v, Value::Obj(_)) || !hooks_fit {
        return Some("not the shape of Claude Code settings; hooks left out".into());
    }
    if !edit(&mut v) {
        return None;
    }
    let mut new_text = pretty(&v);
    if text.ends_with('\n') {
        new_text.push('\n');
    }
    // what another writer saved meanwhile, a key taken out among it, is
    // not written over
    match crate::plugins::claudecode::replace_unless_changed(path, read.as_deref(), &new_text, || Ok(())) {
        Ok(crate::plugins::claudecode::Replaced::Done) => Some(done.into()),
        Ok(crate::plugins::claudecode::Replaced::Changed(_)) => Some("changed meanwhile, hooks left for the next pass".into()),
        Err(e) => Some(e.to_string()),
    }
}

/// Every entry of ours taken out of `v`.  An event left with no entries
/// goes, and so does a `hooks` left empty: they were there for ours.
/// True when anything changed.
fn without_hooks(v: &mut Value) -> bool {
    let Value::Obj(top) = v else { return false };
    let Some(at) = top.iter().position(|(k, _)| k == "hooks") else { return false };
    let Value::Obj(events) = &mut top[at].1 else { return false };
    let mut changed = false;
    for (event, _) in HOOKS {
        let Some(i) = events.iter().position(|(k, _)| k == event) else { continue };
        let Value::Arr(entries) = &mut events[i].1 else { continue };
        let before = entries.len();
        entries.retain(|e| !is_ours(e));
        if entries.len() == before {
            continue;
        }
        changed = true;
        if entries.is_empty() {
            events.remove(i);
        }
    }
    if changed && events.is_empty() {
        top.remove(at);
    }
    changed
}

/// Our entry for each tool and event of `wanted` in `v`, added or repointed at
/// `command`.  True when anything changed.
pub(super) fn with_hooks(v: &mut Value, wanted: &[(&str, &str)], command: &str) -> bool {
    let mut changed = false;
    let hooks = slot(v, "hooks", || obj([]));
    for (event, tool) in wanted {
        let list = slot(hooks, event, || Value::Arr(Vec::new()));
        let Value::Arr(entries) = list else { continue };
        let hook = Value::Arr(vec![obj([("type", Value::from("command")), ("command", Value::from(command))])]);
        let entry = if tool.is_empty() { obj([("hooks", hook)]) } else { obj([("matcher", Value::from(*tool)), ("hooks", hook)]) };
        match entries.iter_mut().find(|e| is_ours(e)) {
            Some(e) if *e == entry => {}
            Some(e) => {
                *e = entry;
                changed = true;
            }
            None => {
                entries.push(entry);
                changed = true;
            }
        }
    }
    changed
}

/// `v` has our entry for `UserPromptSubmit`.
pub(super) fn reports_turn_start(v: &Value) -> bool {
    v.at(&["hooks", "UserPromptSubmit"]).is_some_and(|l| matches!(l, Value::Arr(a) if a.iter().any(is_ours)))
}

/// An entry whose commands are ours.
fn is_ours(entry: &Value) -> bool {
    entry
        .get("hooks")
        .map_or(&[][..], Value::arr)
        .iter()
        .filter_map(|h| h.str_at("command"))
        .any(|c| c.contains("marspot-peer") && c.contains("claude-hook"))
}

/// The text `JSON.stringify(value, null, 2)` gives, which is how
/// Claude Code writes its settings: a file in that form reads back
/// byte for byte after an edit made through this.
pub(crate) fn pretty(v: &Value) -> String {
    let mut out = String::new();
    write_pretty(v, &mut out, 0);
    out
}

fn write_pretty(v: &Value, out: &mut String, depth: usize) {
    let pad = |out: &mut String, d: usize| {
        out.push('\n');
        out.push_str(&"  ".repeat(d));
    };
    match v {
        Value::Arr(a) if !a.is_empty() => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                pad(out, depth + 1);
                write_pretty(x, out, depth + 1);
            }
            pad(out, depth);
            out.push(']');
        }
        Value::Obj(kv) if !kv.is_empty() => {
            out.push('{');
            for (i, (k, x)) in kv.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                pad(out, depth + 1);
                json::write_str(out, k);
                out.push_str(": ");
                write_pretty(x, out, depth + 1);
            }
            pad(out, depth);
            out.push('}');
        }
        other => other.write(out),
    }
}

/// The value at `key` of object `v`, created with `make` when missing.
pub(super) fn slot<'a>(v: &'a mut Value, key: &str, make: impl FnOnce() -> Value) -> &'a mut Value {
    if v.get(key).is_none() {
        v.set(key, make());
    }
    let Value::Obj(kv) = v else { unreachable!("settings are an object") };
    &mut kv.iter_mut().find(|(k, _)| k == key).expect("set above").1
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const SETTINGS: &str = "{\n  \"model\": \"opus\",\n  \"hooks\": {\n    \"PreToolUse\": [\n      {\n        \"matcher\": \"Bash\",\n        \"hooks\": [\n          {\n            \"type\": \"command\",\n            \"command\": \"/x/zsh-colon-guard\"\n          }\n        ]\n      }\n    ]\n  }\n}\n";

    fn dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("pb-hooks-{}", marspot_peer::rand::hex(6)));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// The layout `JSON.stringify(v, null, 2)` produces, empty
    /// containers and nesting included.
    #[test]
    fn pretty_matches_json_stringify() {
        let text = "{\n  \"a\": 1,\n  \"hooks\": {\n    \"PreToolUse\": [\n      {\n        \"matcher\": \"Bash\",\n        \"hooks\": []\n      }\n    ]\n  },\n  \"e\": {},\n  \"s\": \"é \\\"q\\\"\"\n}";
        assert_eq!(pretty(&json::parse(text).unwrap()), text);
    }

    #[test]
    fn hooks_are_added_beside_other_peoples_and_repointed() {
        let d = dir();
        let f = d.join("settings.json");
        std::fs::write(&f, SETTINGS).unwrap();
        assert_eq!(reconcile_file(&f, "'/a/marspot-peer' claude-hook").as_deref(), Some("pane-name hooks installed"));
        let text = std::fs::read_to_string(&f).unwrap();
        let v = json::parse(&text).unwrap();
        let pre = v.at(&["hooks", "PreToolUse"]).unwrap().arr();
        assert_eq!(pre.len(), 2, "the other hook stays");
        assert_eq!(pre[0].str_at("matcher"), Some("Bash"));
        assert_eq!(pre[1].str_at("matcher"), Some("SendMessage"));
        assert_eq!(v.at(&["hooks", "PostToolUse"]).unwrap().arr()[0].str_at("matcher"), Some("ListAgents|SendMessage"));
        // a turn's start lets the messages held for this pane go with it
        let prompt = v.at(&["hooks", "UserPromptSubmit"]).unwrap().arr();
        assert!(prompt.len() == 1 && prompt[0].to_json().contains("/a/marspot-peer' claude-hook"), "{prompt:?}");
        assert!(text.starts_with("{\n  \"model\": \"opus\",\n  \"hooks\": {\n    \"PreToolUse\": [\n      {\n        \"matcher\": \"Bash\""));
        assert!(text.ends_with("}\n"));
        // nothing to do the second time
        assert_eq!(reconcile_file(&f, "'/a/marspot-peer' claude-hook"), None);
        // a new path repoints our entries and adds none
        reconcile_file(&f, "'/b/marspot-peer' claude-hook");
        let v = json::parse(&std::fs::read_to_string(&f).unwrap()).unwrap();
        let pre = v.at(&["hooks", "PreToolUse"]).unwrap().arr();
        assert_eq!(pre.len(), 2);
        assert!(pre[1].to_json().contains("/b/marspot-peer"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_hand_formatted_file_gets_the_hooks_and_keeps_its_values() {
        let d = dir();
        let f = d.join("settings.json");
        let hand = "{ \"model\": \"opus\",\n\t\"env\": {\"A\": \"1\", \"n\": [1, 2.5, true, null]},\n \"hooks\": {\"Stop\": [{\"hooks\": [{\"type\": \"command\", \"command\": \"say done\"}]}]} }\n";
        std::fs::write(&f, hand).unwrap();
        let before = json::parse(hand).unwrap();
        assert_eq!(reconcile_file(&f, "'/a/marspot-peer' claude-hook").as_deref(), Some("pane-name hooks installed"));
        let text = std::fs::read_to_string(&f).unwrap();
        let after = json::parse(&text).unwrap();
        for key in ["model", "env"] {
            assert_eq!(after.get(key), before.get(key), "{key}");
        }
        let stop = after.at(&["hooks", "Stop"]).unwrap().arr();
        assert_eq!((stop.len(), Some(&stop[0])), (2, before.at(&["hooks", "Stop"]).map(|s| &s.arr()[0])), "theirs stays, ours goes after");
        assert!(stop[1].to_json().contains("claude-hook") && stop[1].get("matcher").is_none());
        assert_eq!(after.at(&["hooks", "PreToolUse"]).unwrap().arr()[0].str_at("matcher"), Some("SendMessage"));
        assert_eq!(after.at(&["hooks", "PostToolUse"]).unwrap().arr()[0].str_at("matcher"), Some("ListAgents|SendMessage"));
        // now in Claude Code's own layout, trailing newline kept
        assert_eq!(text, format!("{}\n", pretty(&after)));
        assert_eq!(reconcile_file(&f, "'/a/marspot-peer' claude-hook"), None);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_file_that_is_not_settings_is_never_written() {
        let d = dir();
        let f = d.join("settings.json");
        for odd in ["{ \"model\": ", "[1, 2]\n", "{\"hooks\": []}", "{\"hooks\": {\"PreToolUse\": {}}}"] {
            std::fs::write(&f, odd).unwrap();
            reconcile_file(&f, "'/a/marspot-peer' claude-hook");
            assert_eq!(std::fs::read_to_string(&f).unwrap(), odd);
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Taking ours out gives back the file as it was before they went
    /// in, byte for byte: two other Stop hooks, a hook of another event,
    /// keys nothing here knows, and their order.
    #[test]
    fn removal_takes_out_exactly_our_entries() {
        let d = dir();
        let f = d.join("settings.json");
        let stop = |c: &str| obj([("hooks", Value::Arr(vec![obj([("type", Value::from("command")), ("command", Value::from(c))])]))]);
        let mut v = json::parse(SETTINGS).unwrap();
        slot(&mut v, "hooks", || obj([])).set("Stop", Value::Arr(vec![stop("say done"), stop("/x/notify --stop")]));
        v.set("zeta", obj([("unknown", Value::Arr(vec![Value::Num(1.5), Value::Null]))]));
        let original = format!("{}\n", pretty(&v));
        std::fs::write(&f, &original).unwrap();
        assert_eq!(remove_from_file(&f), None, "nothing of ours: not written");
        reconcile_file(&f, "'/a/marspot-peer' claude-hook");
        let installed = json::parse(&std::fs::read_to_string(&f).unwrap()).unwrap();
        assert_eq!(installed.at(&["hooks", "Stop"]).unwrap().arr().len(), 3);
        assert_eq!(remove_from_file(&f).as_deref(), Some("pane-name hooks removed"));
        assert_eq!(std::fs::read_to_string(&f).unwrap(), original);
        assert_eq!(remove_from_file(&f), None, "and then it is left alone");
        // a file that had no hooks at all has none again
        std::fs::write(&f, "{\n  \"model\": \"opus\"\n}\n").unwrap();
        reconcile_file(&f, "'/a/marspot-peer' claude-hook");
        remove_from_file(&f);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "{\n  \"model\": \"opus\"\n}\n");
        // a missing file is not made, and an odd one not written
        let gone = d.join("none.json");
        assert_eq!(remove_from_file(&gone), None);
        assert!(!gone.exists());
        std::fs::write(&f, "{\"hooks\": {\"Stop\": {}}}").unwrap();
        remove_from_file(&f);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "{\"hooks\": {\"Stop\": {}}}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_config_dir_with_no_settings_file_gets_one_with_the_hooks() {
        let f = dir().join("settings.json");
        assert_eq!(reconcile_file(&f, "'/a/marspot-peer' claude-hook").as_deref(), Some("pane-name hooks installed"));
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(text.ends_with("}\n"), "{text}");
        let v = json::parse(&text).unwrap();
        assert!(v.at(&["hooks", "PreToolUse"]).is_some_and(|l| l.arr().len() == 1));
        assert_eq!(reconcile_file(&f, "'/a/marspot-peer' claude-hook"), None, "and then it is left alone");
    }
}
