//! Codex keeps local Markdown destinations inside its own reader. For a
//! terminal click, resolve the label only in the thread bound to that pane.
use marspot_json::{Value, obj};
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use std::io::{BufRead, BufReader};
use std::sync::Mutex;

use crate::plugins::{handoff::history::codex_rollout, peerbus};
struct Query {
    sid: u64,
    id: i64,
    view: peerbus::ThreadView,
    label: String,
}

#[derive(Default)]
struct Queue {
    running: bool,
    next: Option<Query>,
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue {
    running: false,
    next: None,
});
static REPLY: Mutex<Option<(u64, String, String)>> = Mutex::new(None);

pub(crate) fn take_reply() -> Option<String> {
    let (sid, thread, reply) = REPLY.lock().ok()?.take()?;
    peerbus::threads()
        .get(&sid)
        .filter(|v| v.thread == thread)
        .map(|_| reply)
}

pub(crate) fn request(wire: &str) {
    let Ok(q) = marspot_json::parse(wire) else {
        return;
    };
    let (Some(sid), Some(id), Some(label)) = (
        q.get("sid").and_then(Value::i64),
        q.get("id").and_then(Value::i64),
        q.str_at("label"),
    ) else {
        return;
    };
    if label.is_empty() || label.len() > 2048 {
        return;
    }
    let sid = sid as u64;
    let Some(view) = peerbus::threads().get(&sid).cloned() else {
        return;
    };
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    queue.next = Some(Query {
        sid,
        id,
        view,
        label: label.to_owned(),
    });
    if !queue.running {
        queue.running = true;
        marspot_term::threads::spawn(work);
    }
}

fn work() {
    loop {
        let q = {
            let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
            let Some(q) = queue.next.take() else {
                queue.running = false;
                return;
            };
            q
        };
        let path = codex_rollout(&q.view.home, &q.view.thread)
            .and_then(|p| std::fs::File::open(p).ok())
            .and_then(|f| resolve(BufReader::new(f), &q.label));
        let reply = obj([
            ("id", Value::from(q.id)),
            ("path", path.map_or(Value::Null, Value::Str)),
        ]);
        *REPLY.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((q.sid, q.view.thread, reply.to_json()));
        crate::pump::knock();
    }
}

fn local_file(dest: &str) -> Option<String> {
    if dest.starts_with('/') && !dest.starts_with("//") && !dest.chars().any(char::is_control) {
        return Some(dest.to_owned());
    }
    if !dest.starts_with("file://") || !marspot::osc8::uri_allowed(dest) {
        return None;
    }
    let rest = dest.strip_prefix("file://")?;
    let path = &rest[rest.find('/')?..];
    let path = marspot::link_open::open_arg_for(
        marspot::grid_links::LinkKind::File,
        &format!("file://{path}"),
    )?;
    (!path.chars().any(char::is_control)).then_some(path)
}

fn resolve(mut reader: impl BufRead, label: &str) -> Option<String> {
    let mut found = None;
    let mut record = Vec::new();
    loop {
        record.clear();
        if reader.read_until(b'\n', &mut record).ok()? == 0 {
            break;
        }
        let Ok(line) = std::str::from_utf8(&record) else {
            continue;
        };
        if !line.contains("\"response_item\"") || !line.contains("\"assistant\"") {
            continue;
        }
        let Ok(v) = marspot_json::parse(line) else {
            continue;
        };
        let Some(p) = v.get("payload") else { continue };
        if v.str_at("type") != Some("response_item")
            || p.str_at("role") != Some("assistant")
            || p.str_at("type") != Some("message")
        {
            continue;
        }
        let Some(content) = p.get("content") else {
            continue;
        };
        for item in content.arr() {
            if item.str_at("type") != Some("output_text") {
                continue;
            }
            let Some(text) = item.str_at("text") else {
                continue;
            };
            let mut link = None;
            let mut name = String::new();
            for event in Parser::new(text) {
                match event {
                    Event::Start(Tag::Link { dest_url, .. }) => {
                        link = Some(dest_url);
                        name.clear();
                    }
                    Event::Text(s) | Event::Code(s) if link.is_some() => name.push_str(&s),
                    Event::SoftBreak | Event::HardBreak if link.is_some() => name.push(' '),
                    Event::End(TagEnd::Link) => {
                        if let Some(dest) = link.take()
                            && name.trim() == label
                        {
                            let path = local_file(&dest)?;
                            if found.as_ref().is_some_and(|old| old != &path) {
                                return None;
                            }
                            found = Some(path);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(role: &str, text: &str) -> String {
        let content = obj([("type", "output_text".into()), ("text", text.into())]);
        let payload = obj([
            ("type", "message".into()),
            ("role", role.into()),
            ("content", Value::Arr(vec![content])),
        ]);
        obj([("type", "response_item".into()), ("payload", payload)]).to_json() + "\n"
    }

    #[test]
    fn document_link_resolves_only_an_unambiguous_assistant_markdown_target() {
        let label = "打开 Office 差量存储与审阅的离线 HTML";
        let path = "/tmp/office report.html";
        let user = message("user", &format!("[{label}](/wrong)"));
        let tool = message("tool", &format!("[{label}](/tool)"));
        let run = user
            + &tool
            + &message(
                "assistant",
                &format!(
                    "\u{0060}[{label}](/code)\u{0060} [{label}](<{path}>) [{label}](file:///tmp/office%20report.html)"
                ),
            );
        assert_eq!(resolve(run.as_bytes(), label).as_deref(), Some(path));
        let conflict = run + &message("assistant", &format!("[{label}](/different)"));
        assert_eq!(resolve(conflict.as_bytes(), label), None);
        assert_eq!(
            resolve(
                message("assistant", "[log](file://otherhost/tmp/a)").as_bytes(),
                "log"
            ),
            None
        );
    }
}
