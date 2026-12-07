//! Codex keeps local Markdown destinations inside its own reader. For a
//! terminal click, resolve the label only in the thread bound to that pane.
use marspot_json::{Value, obj};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::io::{BufRead, BufReader};
use std::sync::Mutex;

use crate::plugins::{handoff::history::codex_rollout, peerbus};
struct Query {
    sid: u64,
    id: i64,
    view: peerbus::ThreadView,
    region: Region,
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
static REPLY: Mutex<Option<(u64, peerbus::ThreadView, String)>> = Mutex::new(None);

pub(crate) fn take_reply() -> Option<String> {
    let (sid, view, reply) = REPLY.lock().ok()?.take()?;
    peerbus::threads()
        .get(&sid)
        .filter(|v| v.thread == view.thread && v.home == view.home && v.codex == view.codex)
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
    let row_prefix = q.str_at("row_prefix").unwrap_or_default();
    let row_suffix = q.str_at("row_suffix").unwrap_or_default();
    if row_prefix.len() > 2048 || row_suffix.len() > 2048 {
        return;
    }
    let wrapped = q.get("wrapped").map_or(&[][..], Value::arr);
    let wrapped: Vec<String> = wrapped
        .iter()
        .filter_map(Value::str)
        .map(str::to_owned)
        .collect();
    if wrapped.iter().any(String::is_empty) || wrapped.iter().map(String::len).sum::<usize>() > 2048
    {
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
        region: Region {
            label: label.to_owned(),
            wrapped,
            row_prefix: row_prefix.to_owned(),
            row_suffix: row_suffix.to_owned(),
        },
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
            .and_then(|f| resolve(BufReader::new(f), &q.region));
        let reply = obj([
            ("id", Value::from(q.id)),
            ("path", path.map_or(Value::Null, Value::Str)),
        ]);
        *REPLY.lock().unwrap_or_else(|e| e.into_inner()) = Some((q.sid, q.view, reply.to_json()));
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

struct Region {
    label: String,
    wrapped: Vec<String>,
    row_prefix: String,
    row_suffix: String,
}

impl Region {
    fn matches_wrap(&self, name: &str) -> bool {
        self.wrapped.len() > 1
            && self
                .wrapped
                .iter()
                .try_fold(name, |rest, part| rest.trim_start().strip_prefix(part))
                .is_some_and(str::is_empty)
    }

    fn matches_row(&self, prefix: &str, suffix: &str) -> bool {
        self.row_prefix
            .split_whitespace()
            .eq(prefix.split_whitespace())
            && self
                .row_suffix
                .split_whitespace()
                .eq(suffix.split_whitespace())
    }
}

#[derive(Default)]
struct Targets {
    first: Option<String>,
    blocked: bool,
}

impl Targets {
    fn record(&mut self, path: Option<String>) {
        match path {
            Some(path) if self.first.as_ref().is_none_or(|first| first == &path) => {
                self.first = Some(path);
            }
            _ => self.blocked = true,
        }
    }

    fn unique(self) -> Option<String> {
        if self.blocked { None } else { self.first }
    }
}

#[derive(Default)]
struct Matches {
    label: Targets,
    row: Targets,
    prose: Targets,
    wrapped: Targets,
}

impl Matches {
    fn unique(mut self) -> Option<String> {
        let matched_row = self.row.first.is_some() || self.row.blocked;
        let mut hit = if matched_row { self.row } else { self.label };
        if matched_row && (self.prose.first.is_some() || self.prose.blocked) {
            hit.blocked |= self.prose.blocked;
            hit.record(self.prose.first.take());
        }
        hit.blocked |= self.wrapped.blocked;
        if self.wrapped.first.is_some() {
            hit.record(self.wrapped.first.take());
        }
        hit.unique()
    }
}

#[derive(Default)]
struct TableRow {
    text: String,
    links: Vec<(std::ops::Range<usize>, Option<String>)>,
}

fn scan_message(text: &str, region: &Region, matches: &mut Matches) {
    let mut link = None;
    let mut row = None::<TableRow>;
    let mut name = String::new();
    for event in Parser::new_ext(text, Options::ENABLE_TABLES) {
        match event {
            Event::Start(Tag::TableHead | Tag::TableRow) => row = Some(TableRow::default()),
            Event::Start(Tag::TableCell) => {
                if let Some(row) = &mut row {
                    row.text.push(' ');
                }
            }
            Event::End(TagEnd::TableHead | TagEnd::TableRow) => {
                if let Some(row) = row.take() {
                    for (range, path) in row.links {
                        if region.matches_row(&row.text[..range.start], &row.text[range.end..]) {
                            matches.row.record(path);
                        }
                    }
                }
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                link = Some((dest_url, row.as_ref().map_or(0, |row| row.text.len())));
                name.clear();
            }
            Event::Text(s) | Event::Code(s) => append_text(&s, link.is_some(), &mut name, &mut row),
            Event::SoftBreak | Event::HardBreak => {
                append_text(" ", link.is_some(), &mut name, &mut row);
            }
            Event::End(TagEnd::Link) => {
                if let Some((dest, start)) = link.take() {
                    let name = name.trim();
                    if name == region.label {
                        let path = local_file(&dest);
                        if let Some(row) = &mut row {
                            row.links.push((start..row.text.len(), path.clone()));
                        } else {
                            matches.prose.record(path.clone());
                        }
                        matches.label.record(path);
                    }
                    if region.matches_wrap(name) {
                        matches.wrapped.record(local_file(&dest));
                    }
                }
            }
            _ => {}
        }
    }
}

fn append_text(text: &str, in_link: bool, name: &mut String, row: &mut Option<TableRow>) {
    if in_link {
        name.push_str(text);
    }
    if let Some(row) = row {
        row.text.push_str(text);
    }
}

fn resolve(mut reader: impl BufRead, region: &Region) -> Option<String> {
    let mut matches = Matches::default();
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
            if item.str_at("type") == Some("output_text")
                && let Some(text) = item.str_at("text")
            {
                scan_message(text, region, &mut matches);
            }
        }
    }
    matches.unique()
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

    fn region(label: &str, prefix: &str, suffix: &str) -> Region {
        Region {
            label: label.into(),
            wrapped: Vec::new(),
            row_prefix: prefix.into(),
            row_suffix: suffix.into(),
        }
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
        assert_eq!(
            resolve(run.as_bytes(), &region(label, "", "")).as_deref(),
            Some(path)
        );
        let conflict = run + &message("assistant", &format!("[{label}](/different)"));
        assert_eq!(resolve(conflict.as_bytes(), &region(label, "", "")), None);
        assert_eq!(
            resolve(
                message("assistant", "[log](file://otherhost/tmp/a)").as_bytes(),
                &region("log", "", "")
            ),
            None
        );
    }

    #[test]
    fn document_table_matches_visible_cells_and_keeps_conflicts_inert() {
        let table = "| Page | First | Second |\n| --- | --- | --- |\n| 登录页 | [查看截图](/tmp/first-login.png) | [查看截图](/tmp/second-login.png) |\n| 登录后首页 | [推送总览](/tmp/push.png) | [问题总览](/tmp/issue.png) |";
        let history = message("assistant", table);
        let clicks = [
            (
                region("查看截图", " 登录页      ", "    查看截图     "),
                "/tmp/first-login.png",
            ),
            (
                region("查看截图", " 登录页      查看截图    ", "    "),
                "/tmp/second-login.png",
            ),
            (
                region("推送总览", " 登录后首页   ", "    问题总览"),
                "/tmp/push.png",
            ),
            (
                region("问题总览", " 登录后首页   推送总览    ", "    "),
                "/tmp/issue.png",
            ),
        ];
        for (click, path) in clicks {
            assert_eq!(resolve(history.as_bytes(), &click).as_deref(), Some(path));
        }
        assert_eq!(
            resolve(history.as_bytes(), &region("查看截图", "", "")),
            None
        );
        let changed = history + &message("assistant", &table.replace("first-login", "other-login"));
        assert_eq!(
            resolve(
                changed.as_bytes(),
                &region("查看截图", "登录页", "查看截图")
            ),
            None
        );
        assert_eq!(
            resolve(
                changed.as_bytes(),
                &region("查看截图", "登录页 查看截图", "")
            )
            .as_deref(),
            Some("/tmp/second-login.png")
        );
    }

    #[test]
    fn independent_links_across_a_row_break_cannot_open_a_third_target() {
        let history = message("assistant", "[Before](/tmp/one)\n\n[After](/tmp/two)");
        let mut click = region("After", "", "");
        click.wrapped = vec!["Before".into(), "After".into()];
        assert_eq!(
            resolve(history.as_bytes(), &click).as_deref(),
            Some("/tmp/two")
        );
        let ambiguous = history + &message("assistant", "[BeforeAfter](/tmp/three)");
        assert_eq!(resolve(ambiguous.as_bytes(), &click), None);

        let actual_wrap = message("assistant", "[Before After](/tmp/wrapped)");
        assert_eq!(
            resolve(actual_wrap.as_bytes(), &click).as_deref(),
            Some("/tmp/wrapped")
        );
    }

    #[test]
    fn a_prose_target_cannot_be_shadowed_by_a_visually_equal_table_row() {
        let history = message(
            "assistant",
            "| A | B | C |\n| --- | --- | --- |\n| Left | [Label](/tmp/table) | Right |",
        );
        let history = history + &message("assistant", "Left    [Label](/tmp/prose)    Right");
        assert_eq!(
            resolve(history.as_bytes(), &region("Label", "Left", "Right")),
            None
        );
    }
}
