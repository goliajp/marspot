use super::*;

/// What a message answers and whether it wants an answer ride in its
/// first lines, where the message process reads them back.
#[test]
fn an_answer_names_its_question_in_its_first_line() {
    let m = marked("yes", Some("q-1"), true);
    assert_eq!(m, "marspot-in-reply-to: q-1\nyes");
    assert_eq!(crate::mail::letter::marks(&m), (Some("q-1".into()), true));
    assert_eq!(crate::mail::letter::marks(&marked("fyi", None, false)), (None, false));
    assert_eq!(marked("plain", None, true), "plain");
    assert_eq!(marked("", Some("q-1"), true), "", "nothing to send stays nothing");
}

fn server() -> Server {
    Server::at(std::env::temp_dir().join("mcp-no-such-app.sock"), None).waiting(std::time::Duration::from_millis(50))
}

fn names(r: &Value) -> Vec<String> {
    r.at(&["result", "tools"]).unwrap().arr().iter().filter_map(|t| t.str_at("name")).map(String::from).collect()
}

#[test]
fn initialize_and_tool_listing() {
    let mut s = server();
    let r = s.handle(r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"codex-mcp-client"}}}"#, 0).unwrap();
    assert_eq!(r.at(&["result", "protocolVersion"]).and_then(Value::str), Some("2025-06-18"));
    assert!(s.handle(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#, 0).is_none());
    let r = s.handle(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#, 0).unwrap();
    assert_eq!(names(&r), ["ListAgents", "SendMessage", "Panes", "PaneOpen", "PaneSend", "PaneRun", "PaneRead", "PaneSet", "HelperStart", "Helpers", "HelperStop", "HelperExtend", "ProcStop"]);
    for t in &r.at(&["result", "tools"]).unwrap().arr()[..2] {
        assert!(t.str_at("description").unwrap().contains("`name#code`") && t.str_at("description").unwrap().contains("`kind:name`"));
    }
    let r = s.handle(r#"{"jsonrpc":"2.0","id":2,"method":"nope"}"#, 0).unwrap();
    assert_eq!(r.at(&["error", "code"]).and_then(Value::i64), Some(-32601));
}

/// Claude Code has its own ListAgents and SendMessage.
#[test]
fn mcp_a_claude_client_gets_only_the_pane_tools() {
    let mut s = server();
    s.handle(r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"clientInfo":{"name":"claude-code","version":"2"}}}"#, 0);
    let r = s.handle(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#, 0).unwrap();
    assert_eq!(names(&r), ["Panes", "PaneOpen", "PaneSend", "PaneRun", "PaneRead", "PaneSet", "HelperStart", "Helpers", "HelperStop", "HelperExtend", "ProcStop"]);
    // the read wait's cap is in the schema the client sees
    let read = r.at(&["result", "tools"]).unwrap().arr().iter().find(|t| t.str_at("name") == Some("PaneRead")).unwrap();
    assert_eq!(read.at(&["inputSchema", "properties", "timeout_s", "maximum"]).and_then(Value::i64), Some(1795));
}

/// A send from a thread marspot has no record for names the reason
/// and sends nothing.
#[test]
fn a_send_from_an_unknown_thread_is_an_error() {
    let mut s = server();
    let line = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"SendMessage","arguments":{"to":"x","message":"hi"},"_meta":{"threadId":"00000000-0000-0000-0000-000000000000"}}}"#;
    let r = s.handle(line, 0).unwrap();
    assert_eq!(r.at(&["result", "isError"]).and_then(Value::bool), Some(true));
    let text = r.at(&["result", "content"]).unwrap().arr()[0].str_at("text").unwrap();
    assert!(text.contains("has no inbox"), "{text}");
    let no_meta = r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"SendMessage","arguments":{"to":"x","message":"hi"}}}"#;
    let r = s.handle(no_meta, 0).unwrap();
    assert_eq!(r.at(&["result", "isError"]).and_then(Value::bool), Some(true));
}

/// A list answers a session with no record as well as any.
#[test]
fn the_lists_do_not_wait_for_a_binding() {
    use std::time::{Duration, Instant};
    let d = std::env::temp_dir().join(format!("mcp-lists-{}", crate::rand::hex(6)));
    std::fs::create_dir_all(&d).unwrap();
    let socket = d.join("app.sock");
    let app = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    // hung up on once, then gone
    let hang_up = std::thread::spawn(move || app.accept().map(drop));
    let mut s = Server::at(socket, None).waiting(Duration::from_secs(20));
    let began = Instant::now();
    let line = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"ListAgents","arguments":{},"_meta":{"threadId":"00000000-0000-0000-0000-000000000000"}}}"#;
    let r = s.handle(line, 0).unwrap();
    assert_eq!(r.at(&["result", "isError"]).and_then(Value::bool), Some(false));
    s.handle(&line.replace("ListAgents", "Panes"), 0).unwrap();
    assert!(began.elapsed() < Duration::from_secs(15), "{:?}", began.elapsed());
    hang_up.join().unwrap().unwrap();
    std::fs::remove_dir_all(&d).unwrap();
}

/// Every client is offered the helper tools, so every `initialize`
/// answer says when to start a helper; only Claude Code is told how
/// to load a deferred tool.
#[test]
fn mcp_initialize_says_when_to_start_a_helper() {
    for (client, deferred) in [("claude-code", true), ("codex-mcp-client", false), ("gemini-cli-mcp-client", false), ("kimi", false)] {
        let mut s = server();
        let line = format!(r#"{{"jsonrpc":"2.0","id":0,"method":"initialize","params":{{"clientInfo":{{"name":"{client}"}}}}}}"#);
        let r = s.handle(&line, 0).unwrap();
        let text = r.at(&["result", "instructions"]).and_then(Value::str).expect("instructions");
        for phrase in ["HelperStart", "`codex exec`", "`claude -p`", "`gemini -p`", "more than a minute or two", "a few seconds"] {
            assert!(text.contains(phrase), "{client}: {phrase}");
        }
        assert_eq!(text.contains("ToolSearch"), deferred, "{client}");
        assert!(text.len() < 1024, "{client}: {} bytes", text.len());
        let listed = s.handle(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#, 0).unwrap();
        assert!(names(&listed).iter().any(|n| n == "HelperStart"), "{client}");
    }
}
