//! Codex keeps local Markdown destinations inside its own reader. For a
//! terminal click, resolve the label only in the thread bound to that pane.
use marspot_json::{Value, obj};
use marspot_term::lx_info;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::io::{BufRead, BufReader};
use std::path::Path;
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
    let same = peerbus::threads()
        .get(&sid)
        .is_some_and(|v| v.thread == view.thread && v.home == view.home && v.codex == view.codex);
    if !same {
        lx_info!(
            "codex.document_link.dropped",
            "the pane's conversation changed while its label was looked up",
            sid = sid,
            thread = view.thread
        );
    }
    same.then_some(reply)
}

pub(crate) fn request(wire: &str) {
    let Ok(q) = marspot_json::parse(wire) else {
        lx_info!("codex.document_link.skipped", "the request from the core is not json", reason = "parse");
        return;
    };
    let (Some(sid), Some(id), Some(label)) = (
        q.get("sid").and_then(Value::i64),
        q.get("id").and_then(Value::i64),
        q.str_at("label"),
    ) else {
        lx_info!("codex.document_link.skipped", "the request lacks sid, id or label", reason = "fields");
        return;
    };
    if label.is_empty() || label.len() > 2048 {
        lx_info!("codex.document_link.skipped", "the label is empty or too long", reason = "label", bytes = label.len());
        return;
    }
    let row_prefix = q.str_at("row_prefix").unwrap_or_default();
    let row_suffix = q.str_at("row_suffix").unwrap_or_default();
    if row_prefix.len() > 2048 || row_suffix.len() > 2048 {
        lx_info!("codex.document_link.skipped", "the row around the label is too long", reason = "row");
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
        lx_info!("codex.document_link.skipped", "a wrapped part is empty or the parts are too long", reason = "wrapped");
        return;
    }
    let sid = sid as u64;
    let Some(view) = peerbus::threads().get(&sid).cloned() else {
        lx_info!(
            "codex.document_link.skipped",
            "the pane is bound to no codex conversation",
            reason = "unbound",
            sid = sid,
            label = label,
            bound = peerbus::threads().len()
        );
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
        let rollout = codex_rollout(&q.view.home, &q.view.thread);
        let file = rollout.as_ref().map(std::fs::File::open);
        let resolved = match &file {
            Some(Ok(f)) => resolve(BufReader::new(f), &q.region),
            _ => Resolved::default(),
        };
        lx_info!(
            "codex.document_link.resolved",
            "a click on a codex label was looked up in the pane's conversation",
            sid = q.sid,
            thread = q.view.thread,
            home = q.view.home.display(),
            rollout = match (&rollout, &file) {
                (Some(p), Some(Ok(_))) => p.display().to_string(),
                (Some(p), _) => format!("unreadable:{}", p.display()),
                (None, _) => "not_found".to_owned(),
            },
            label = q.region.label,
            wrapped = q.region.wrapped.join("|"),
            candidates = resolved.candidates.join(" ; "),
            outcome = resolved.outcome(),
        );
        let path = resolved.path;
        let reply = obj([
            ("id", Value::from(q.id)),
            ("path", path.map_or(Value::Null, Value::Str)),
        ]);
        *REPLY.lock().unwrap_or_else(|e| e.into_inner()) = Some((q.sid, q.view, reply.to_json()));
        crate::pump::knock();
    }
}

fn local_file(dest: &str, cwd: Option<&str>) -> Option<String> {
    if dest.chars().any(char::is_control) {
        return None;
    }
    if dest.starts_with('/') && !dest.starts_with("//") {
        return Some(dest.to_owned());
    }
    if !dest.starts_with("file://") {
        // a destination with no scheme is relative to the conversation's
        // cwd; `~` is shell syntax, not a path under the cwd, so it stays inert
        let scheme = dest
            .split_once(':')
            .is_some_and(|(head, _)| head.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)));
        if scheme || dest.is_empty() || dest.starts_with(['#', '?', '~']) {
            return None;
        }
        let dest = marspot::link_open::open_arg_for(
            marspot::grid_links::LinkKind::File,
            &format!("file://{dest}"),
        )?;
        let path = Path::new(cwd?).join(dest);
        return path.to_str().filter(|p| !p.chars().any(char::is_control)).map(str::to_owned);
    }
    if !marspot::osc8::uri_allowed(dest) {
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
    candidates: Vec<String>,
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

fn scan_message(text: &str, cwd: Option<&str>, region: &Region, matches: &mut Matches) {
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
                    let label = name == region.label;
                    let wrap = region.matches_wrap(name);
                    if label || wrap {
                        matches.candidates.push(format!(
                            "{}{}({dest})->{}",
                            if label { "label" } else { "" },
                            if wrap { "wrap" } else { "" },
                            local_file(&dest, cwd).as_deref().unwrap_or("none"),
                        ));
                    }
                    if label {
                        let path = local_file(&dest, cwd);
                        if let Some(row) = &mut row {
                            row.links.push((start..row.text.len(), path.clone()));
                        } else {
                            matches.prose.record(path.clone());
                        }
                        matches.label.record(path);
                    }
                    if wrap {
                        matches.wrapped.record(local_file(&dest, cwd));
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

#[derive(Default)]
struct Resolved {
    path: Option<String>,
    candidates: Vec<String>,
}

impl Resolved {
    fn outcome(&self) -> &'static str {
        match (&self.path, self.candidates.is_empty()) {
            (Some(_), _) => "hit",
            (None, true) => "no_link_with_this_label",
            (None, false) => "ambiguous_or_not_a_local_file",
        }
    }
}

fn resolve(mut reader: impl BufRead, region: &Region) -> Resolved {
    let mut matches = Matches::default();
    let mut cwd = None::<String>;
    let mut record = Vec::new();
    loop {
        record.clear();
        match reader.read_until(b'\n', &mut record) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => return Resolved::default(),
        }
        let Ok(line) = std::str::from_utf8(&record) else {
            continue;
        };
        if line.contains("\"turn_context\"") || line.contains("\"session_meta\"") {
            if let Ok(v) = marspot_json::parse(line)
                && matches!(v.str_at("type"), Some("turn_context" | "session_meta"))
                && let Some(dir) = v.get("payload").and_then(|p| p.str_at("cwd"))
                && dir.starts_with('/')
            {
                cwd = Some(dir.to_owned());
            }
            continue;
        }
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
                scan_message(text, cwd.as_deref(), region, &mut matches);
            }
        }
    }
    let candidates = std::mem::take(&mut matches.candidates);
    Resolved {
        path: matches.unique(),
        candidates,
    }
}

#[cfg(test)]
#[path = "document_links_tests.rs"]
mod tests;
