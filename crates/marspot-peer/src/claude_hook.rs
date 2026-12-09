//! `marspot-peer claude-hook`: Claude Code hooks that let a Claude
//! session address peers by marspot pane name, the way a Codex session
//! does with the MCP tools.
//!
//! Claude Code resolves `SendMessage`'s `to` against the names sessions
//! give themselves.  Before the call, a pane name is turned into the
//! `uds:` address of that pane (of the session in it, while no message
//! process serves the pane's address), which Claude Code takes
//! as it takes a reply address.  After `ListAgents`, the pane names are
//! attached to the listing as context, with where the messages this
//! pane sent stand; after `SendMessage`, where the one just sent stands.  A name no pane has is left
//! exactly as it was, so outside marspot, and for every other name,
//! the hook does nothing; one written with a code or an agent in front
//! can only be a pane's, and is refused when no pane fits.

use std::time::Instant;

use crate::claude_drop::Sender;
use crate::hook_report::hold_deadline;
use crate::envelope::Mode;
use crate::json::{self, Value, obj};
use crate::panes::{self, Pane};
use crate::peers;
use crate::registry::Entry;
use crate::resolve::{self, Target};

/// The hook's answer to one event, as the JSON Claude Code reads on
/// stdout; None to leave the call alone.
pub fn answer(input: &str) -> Option<String> {
    // every wait on the message process below shares this one bound
    let deadline = hold_deadline();
    let v = json::parse(input).ok()?;
    let event = v.str_at("hook_event_name")?;
    let entries = peers::live_entries();
    if event == "Stop" || event == "UserPromptSubmit" {
        // a start lets go the messages held for this pane into the turn
        report_turn(&v, &entries, event == "Stop", deadline);
        return None;
    }
    let tool = v.str_at("tool_name")?;
    let panes = panes::live(&entries);
    if panes.is_empty() {
        return None;
    }
    let out = match (event, tool) {
        ("PreToolUse", "SendMessage") => {
            // the turn the message is sent in is known before it arrives,
            // so an answer sent in it is matched to the question
            report_turn(&v, &entries, false, deadline);
            let sender = me(&v, &entries).and_then(|e| {
                let mode = if v.str_at("permission_mode") == Some("bypassPermissions") { Mode::Bypass } else { Mode::Prompting };
                Some(Sender { socket: e.socket.clone()?, name: peers::display_name(e, &panes), mode })
            });
            before_send(v.get("tool_input")?, &panes, sender.as_ref(), deadline)?
        }
        ("PostToolUse", "ListAgents") => {
            let me = me(&v, &entries);
            let mut text = pane_context(&entries, &panes, me);
            if let Some(more) = me.and_then(|m| crate::asker::pending(m.pid, Some(deadline))) {
                text.push('\n');
                text.push_str(&more);
            }
            obj([("hookEventName", Value::from("PostToolUse")), ("additionalContext", Value::from(text))])
        }
        ("PostToolUse", "SendMessage") => {
            // Claude Code's own result says only that the message reached
            // an inbox; where it stands is the record's to say
            let to = v.get("tool_input")?.str_at("to")?;
            let call = tool_call(&v)?;
            let text = crate::asker::after_send_to(me(&v, &entries)?.pid, to, &panes, call, deadline)?;
            obj([("hookEventName", Value::from("PostToolUse")), ("additionalContext", Value::from(text))])
        }
        _ => return None,
    };
    Some(obj([("hookSpecificOutput", out)]).to_json())
}

/// The calling session's record.
fn me<'a>(v: &Value, entries: &'a [Entry]) -> Option<&'a Entry> {
    v.str_at("session_id").and_then(|s| entries.iter().find(|e| !e.ours && e.session_id.as_deref() == Some(s)))
}

/// Tell the message process of this session's turn: under way (before a
/// send) or ended (`Stop`, with the turn's last text).  The messages the
/// turn took up are read from its transcript there.  Before a send the
/// tool call is announced, so the send is told apart from older ones.
fn report_turn(v: &Value, entries: &[Entry], end: bool, deadline: Instant) {
    let Some(session) = v.str_at("session_id") else { return };
    let Some(me) = entries.iter().find(|e| !e.ours && e.session_id.as_deref() == Some(session)) else { return };
    let transcript = v.str_at("transcript_path").filter(|p| crate::hook_report::is_transcript(p));
    let mode = v.str_at("permission_mode").map(|m| if m == "bypassPermissions" { Mode::Bypass } else { Mode::Prompting });
    let t = crate::hook_report::Turn {
        pid: me.pid,
        session,
        end,
        failed: false,
        ids: Vec::new(),
        opened: Vec::new(),
        transcript,
        text: v.str_at("last_assistant_message").filter(|_| end),
        mode,
    };
    crate::hook_report::turn_by(&t, tool_call(v).filter(|_| !end), deadline);
}

/// The tool call an event is about; Claude Code probes its hook
/// matchers with an empty one, which the record would refuse as a name
/// and with it the whole report.
fn tool_call(v: &Value) -> Option<&str> {
    v.str_at("tool_use_id").filter(|c| !c.is_empty())
}

fn before_send(input: &Value, panes: &[Pane], sender: Option<&Sender>, deadline: Instant) -> Option<Value> {
    let to = input.str_at("to")?;
    if let Some(path) = to.strip_prefix("uds:") {
        // a pane's session written to at its own inbox would get the
        // message around the record, and its answer would go nowhere
        let p = panes.iter().find(|p| p.has_inbox() && p.socket == path && p.address.is_some())?;
        return Some(to_pane(input, p, None, sender, deadline));
    }
    let targets: Vec<Target> = panes.iter().map(Pane::target).collect();
    match resolve::resolve(to, &targets) {
        Ok(hit) if !panes[hit.index].has_inbox() => Some(deny(panes[hit.index].no_inbox_text())),
        Ok(hit) => Some(to_pane(input, &panes[hit.index], hit.note, sender, deadline)),
        Err(miss) if miss.unknown && !resolve::is_pane_form(to) => None,
        Err(miss) => Some(deny(miss.text)),
    }
}

/// The call sent on to pane `p`, or refused while nobody takes
/// connections at its address: Claude Code writes the socket itself,
/// so the hook puts the message into the pane's record instead.
fn to_pane(input: &Value, p: &Pane, note: Option<String>, sender: Option<&Sender>, deadline: Instant) -> Value {
    if p.address.is_some() && !p.served_now() {
        return deny(match sender {
            Some(s) => crate::claude_drop::refusal(input, p, s, deadline),
            None => format!("{}'s marspot is restarting its message process, so nothing was sent. Send it again in a few seconds", p.target().full_name()),
        });
    }
    let mut rewritten = input.clone();
    rewritten.set("to", Value::from(format!("uds:{}", p.send_to())));
    let mut out = obj([("hookEventName", Value::from("PreToolUse")), ("updatedInput", rewritten)]);
    if let Some(note) = note {
        out.set("additionalContext", Value::from(format!("{note}.")));
    }
    out
}

fn deny(reason: String) -> Value {
    obj([("hookEventName", Value::from("PreToolUse")), ("permissionDecision", Value::from("deny")), ("permissionDecisionReason", Value::from(reason))])
}

/// The panes, one per row: the name to send to, the agent, whether it
/// is busy, the full name when the row leads with the plain one, and
/// what the session is called in the listing above.
pub fn pane_context(entries: &[Entry], panes: &[Pane], me: Option<&Entry>) -> String {
    let mut out = format!(
        "marspot pane names. Each is also an address: pass it as SendMessage `to` and it reaches the session in that pane.\n{}\n",
        resolve::FORMS
    );
    let mut rows: Vec<&Pane> = panes.iter().collect();
    marspot_sort::by(&mut rows, |a, b| a.name.cmp(&b.name));
    for p in rows {
        let full = p.full_name_if_not_shown().map(|f| format!("  ({f})")).unwrap_or_default();
        if !p.has_inbox() {
            out.push_str(&format!("  {}  {}  no inbox yet{full} → cannot be sent to\n", p.name, p.agent.as_deref().unwrap_or("agent")));
            continue;
        }
        let Some(e) = entries.iter().find(|e| e.pid == p.pid) else { continue };
        let kind = p.agent.as_deref().unwrap_or(e.kind());
        let what = if me.is_some_and(|m| m.pid == e.pid) {
            "this session".to_string()
        } else if p.routed {
            // its host decides what reaches it: never point at the
            // agent's own listing, whose address skips the host
            "reached through its host; send to this name only".to_string()
        } else {
            match e.name.as_deref() {
                Some(n) if n != p.name => format!("listed above as \"{n}\""),
                _ => "listed above under the same name".to_string(),
            }
        };
        out.push_str(&format!("  {}  {kind}  {}{full} → {what}\n", p.name, e.status.as_deref().unwrap_or("?")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::Agent;

    fn pane(base: &str, code: u16, agent: &str, shown: &str, pid: i32) -> Pane {
        Pane { name: shown.into(), pid, socket: format!("/tmp/cc-socks/{pid}.sock"), code: Some(code), base: Some(base.into()), agent: Some(agent.into()), shadow: false, routed: false, sid: None, address: None }
    }

    fn send(to: &str, panes: &[Pane]) -> Option<Value> {
        before_send(&obj([("to", Value::from(to)), ("message", Value::from("hi")), ("summary", Value::from("s"))]), panes, None, Instant::now())
    }

    fn address(out: Option<Value>) -> Option<String> {
        out?.get("updatedInput")?.str_at("to").map(str::to_string)
    }

    fn refusal(out: Option<Value>) -> Option<String> {
        let out = out?;
        assert_eq!(out.str_at("permissionDecision"), Some("deny"));
        out.str_at("permissionDecisionReason").map(str::to_string)
    }

    #[test]
    fn a_pane_name_becomes_its_sessions_address() {
        let panes = vec![pane("gds", 2000, "claude", "gds", 1), pane("spg", 1024, "claude", "spg#1024", 2), pane("spg", 9906, "codex", "spg#9906", 3)];
        let out = send("gds", &panes).unwrap();
        let updated = out.get("updatedInput").unwrap();
        assert_eq!(updated.str_at("to"), Some("uds:/tmp/cc-socks/1.sock"));
        assert_eq!(updated.str_at("message"), Some("hi"), "the rest of the call is kept");
        assert_eq!(address(send("gds#2000", &panes)).as_deref(), Some("uds:/tmp/cc-socks/1.sock"));
        assert_eq!(address(send("claude:spg", &panes)).as_deref(), Some("uds:/tmp/cc-socks/2.sock"));
        assert_eq!(address(send("codex:spg", &panes)).as_deref(), Some("uds:/tmp/cc-socks/3.sock"));
        assert_eq!(address(send("spg#9906", &panes)).as_deref(), Some("uds:/tmp/cc-socks/3.sock"));
        // not a pane name, or already an address: left alone
        assert!(send("luna-7e", &panes).is_none());
        assert!(send("uds:/a.sock", &panes).is_none());
        // two panes of one name: refused with the names to pick from
        assert_eq!(
            refusal(send("spg", &panes)).unwrap(),
            "2 panes are named \"spg\": spg#1024 (claude), spg#9906 (codex). Send again to one of them, or to claude:spg or codex:spg."
        );
        // a full name whose pane is gone can only have been a pane
        assert!(refusal(send("spg#4410", &panes)).unwrap().starts_with("no pane is named \"spg#4410\". The panes are: gds#2000 (claude)"));
        assert_eq!(refusal(send("kimi:gds#2000", &panes)).unwrap(), "gds#2000 runs claude, not kimi");
    }

    /// A pane with an address is sent to at that address, which
    /// outlives the session in it; while nobody takes connections there
    /// the call is refused, never sent around it to the session's inbox.
    /// A pane's session named by its inbox is sent to at its address.
    #[test]
    fn a_pane_address_is_where_a_name_goes() {
        let dir = std::path::PathBuf::from(format!("/tmp/mph-{}", crate::rand::hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        let served = dir.join("mp-abcdef-2000.sock");
        let _l = std::os::unix::net::UnixListener::bind(&served).unwrap();
        let unserved = dir.join("mp-abcdef-1024.sock");
        let at = |p: Pane, a: &std::path::Path| Pane { address: Some(a.to_str().unwrap().into()), ..p };
        let panes = vec![at(pane("gds", 2000, "claude", "gds", 1), &served), at(pane("spg", 1024, "claude", "spg", 2), &unserved)];
        assert_eq!(address(send("gds", &panes)), Some(format!("uds:{}", served.display())));
        assert_eq!(address(send("uds:/tmp/cc-socks/1.sock", &panes)), Some(format!("uds:{}", served.display())));
        let why = refusal(send("spg", &panes)).unwrap();
        assert_eq!(why, "spg#1024's marspot is restarting its message process, so nothing was sent. Send it again in a few seconds");
        assert!(refusal(send("uds:/tmp/cc-socks/2.sock", &panes)).is_some());
        assert!(send("uds:/tmp/cc-socks/9.sock", &panes).is_none(), "a session in no pane is left alone");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Claude Code is not left to send where the hook cannot: a pane
    /// without an inbox is refused by its full name with the reason,
    /// and the name it shares with a pane that has one is refused as
    /// two panes, never rewritten to the one that can be reached.
    #[test]
    fn a_pane_without_an_inbox_is_refused_and_keeps_its_name_from_meaning_another() {
        let unbound = Pane { socket: String::new(), ..pane("proj", 7359, "codex", "proj#7359", 77) };
        let panes = vec![pane("proj", 1807, "codex", "proj#1807", 2), unbound];
        assert_eq!(
            refusal(send("proj#7359", &panes)).unwrap(),
            "proj#7359 has no inbox yet: marspot does not know for certain which codex session that pane runs, so nothing was sent. Try again later"
        );
        assert_eq!(
            refusal(send("proj", &panes)).unwrap(),
            "2 panes are named \"proj\": proj#1807 (codex), proj#7359 (codex). Send again to one of them."
        );
        assert_eq!(address(send("proj#1807", &panes)).as_deref(), Some("uds:/tmp/cc-socks/2.sock"));
        let context = pane_context(&[], &panes, None);
        assert!(context.contains("  proj#7359  codex  no inbox yet → cannot be sent to\n"), "{context}");
    }

    #[test]
    fn a_full_name_reaches_a_pane_that_changed_directory() {
        let panes = vec![pane("alt", 1024, "claude", "alt", 2)];
        let out = send("spg#1024", &panes).unwrap();
        assert_eq!(out.get("updatedInput").unwrap().str_at("to"), Some("uds:/tmp/cc-socks/2.sock"));
        assert_eq!(out.str_at("additionalContext"), Some("spg#1024 is now called alt#1024."));
    }

    #[test]
    fn the_context_maps_pane_names_to_listed_names() {
        let e = |pid: i32, name: &str, agent: Option<Agent>| Entry {
            pid,
            session_id: None,
            name: Some(name.into()),
            cwd: None,
            socket: Some(format!("/tmp/cc-socks/{pid}.sock")),
            status: Some("idle".into()),
            proc_start: None,
            started_at_ms: None,
            features: Vec::new(),
            ours: agent.is_some(),
            class: None,
            relay: None,
            owner: None,
            agent,
            agent_pid: None,
            spool: None,
        };
        let entries = vec![e(1, "gds", Some(Agent::Codex)), e(2, "inputx-6a", None), e(3, "marspot-03", None), e(4, "marspot#9906", Some(Agent::Kimi))];
        let panes = vec![pane("gds", 2000, "codex", "gds", 1), pane("inputx", 3000, "claude", "inputx", 2), pane("marspot", 1024, "claude", "marspot#1024", 3), pane("marspot", 9906, "kimi", "marspot#9906", 4)];
        let text = pane_context(&entries, &panes, Some(&entries[2]));
        assert!(text.contains("`name#code`") && text.contains("`kind:name`"), "{text}");
        assert!(text.contains("  gds  codex  idle  (gds#2000) → listed above under the same name\n"), "{text}");
        assert!(text.contains("  inputx  claude  idle  (inputx#3000) → listed above as \"inputx-6a\"\n"), "{text}");
        assert!(text.contains("  marspot#1024  claude  idle → this session\n"), "{text}");
        assert!(text.contains("  marspot#9906  kimi  idle → listed above under the same name\n"), "{text}");
    }

    /// A session whose host routes what it is sent is never tied to the
    /// agent's own listing: sending there would skip the host.
    #[test]
    fn a_routed_row_names_no_listing() {
        let entry = Entry { pid: 5, session_id: None, name: Some("embed-agent-5".into()), cwd: None, socket: Some("/tmp/cc-socks/5.sock".into()), status: Some("idle".into()), proc_start: None, started_at_ms: None, features: Vec::new(), ours: false, class: None, relay: None, owner: None, agent: None, agent_pid: None, spool: None };
        let routed = Pane { name: "host.w1".into(), pid: 5, socket: "/r/divert/1.sock".into(), code: None, base: None, agent: Some("claude".into()), shadow: false, routed: true, sid: None, address: None };
        let text = pane_context(std::slice::from_ref(&entry), &[routed], None);
        assert!(text.contains("  host.w1  claude  idle → reached through its host; send to this name only\n"), "{text}");
        assert!(!text.contains("embed-agent-5"), "{text}");
    }
}
