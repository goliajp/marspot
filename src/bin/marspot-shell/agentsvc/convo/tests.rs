use std::io::Write;
use std::path::PathBuf;

use marspot_adapters::claude::convo::convo_fold;
use marspot_agent::types::convo::{CallStatus, ConvoCaps, ConvoFold, ConvoMsg, ConvoRole, ConvoSink};

use super::held::{Convo, RING};
use super::page;

const FIXTURE: &str = include_str!("../../../../../crates/marspot-adapters/src/claude/fixtures/convo_session.jsonl");

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("marspot-convo-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[derive(Default)]
struct All(Vec<ConvoMsg>);

impl ConvoSink for All {
    fn message(&mut self, m: ConvoMsg) {
        self.0.push(m);
    }
    fn status(&mut self, seq: u64, s: CallStatus) {
        if let Some(m) = self.0.iter_mut().find(|m| m.seq == seq) {
            m.status = Some(s);
        }
    }
}

fn whole(text: &str) -> Vec<ConvoMsg> {
    let mut all = All::default();
    convo_fold(text.as_bytes(), &mut ConvoFold::from_start(), &ConvoCaps::DEFAULT, &mut all);
    all.0
}

fn append(path: &PathBuf, text: &str) {
    std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap().write_all(text.as_bytes()).unwrap();
}

#[test]
fn convo_follows_a_record_as_it_is_written() {
    let d = dir("follow");
    let path = d.join("s.jsonl");
    let lines: Vec<&str> = FIXTURE.split_inclusive('\n').collect();
    let half = lines.len() / 2;
    append(&path, &lines[..half].concat());
    let mut c = Convo::new("s".into(), path.clone(), convo_fold);
    assert!(c.catch_up());
    let first_rev = c.rev;
    assert!(!c.catch_up(), "nothing new: no change");
    append(&path, &lines[half..].concat());
    assert!(c.catch_up());
    let (msgs, older) = c.newest(usize::MAX);
    assert_eq!(msgs, whole(FIXTURE), "folded in two steps, the same messages as the whole record");
    assert!(!older);
    let changed = c.since(first_rev);
    assert!(!changed.is_empty() && changed.len() < msgs.len(), "only what came or changed after the cursor");
    assert!(c.has_since(c.epoch, first_rev));
    assert!(c.since(c.rev).is_empty());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn convo_a_replaced_record_starts_a_new_epoch() {
    let d = dir("replace");
    let path = d.join("s.jsonl");
    append(&path, FIXTURE);
    let mut c = Convo::new("s".into(), path.clone(), convo_fold);
    c.catch_up();
    let (epoch, rev) = (c.epoch, c.rev);
    std::fs::remove_file(&path).unwrap();
    append(&path, FIXTURE.split_inclusive('\n').next().unwrap());
    c.catch_up();
    assert_ne!(c.epoch, epoch);
    assert!(!c.has_since(epoch, rev), "a cursor of the old record is answered with a snapshot");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn convo_ring_is_bounded_and_a_cursor_past_a_drop_is_stale() {
    let d = dir("ring");
    let path = d.join("s.jsonl");
    let say = |i: usize| format!("{{\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":\"line {i}\"}},\"timestamp\":\"2026-01-05T09:00:00.000Z\"}}\n");
    append(&path, &(0..10).map(say).collect::<String>());
    let mut c = Convo::new("s".into(), path.clone(), convo_fold);
    c.catch_up();
    let early = c.rev;
    append(&path, &(10..RING + 20).map(say).collect::<String>());
    c.catch_up();
    assert_eq!(c.ring.len(), RING);
    assert!(!c.has_since(c.epoch, early), "messages after the cursor were let go");
    let (page, older) = c.newest(50);
    assert_eq!(page.len(), 50);
    assert!(older);
    assert_eq!(page.last().map(|m| m.text.as_str()), Some(format!("line {}", RING + 19).as_str()));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn convo_pages_back_and_expands_from_the_record() {
    let d = dir("page");
    let path = d.join("s.jsonl");
    append(&path, FIXTURE);
    let all = whole(FIXTURE);
    let last = all.last().unwrap().seq;
    let (got, older) = page::before(&path, convo_fold, last, 3).unwrap();
    let want: Vec<u64> = all[all.len() - 4..all.len() - 1].iter().map(|m| m.seq).collect();
    assert_eq!(got.iter().map(|m| m.seq).collect::<Vec<_>>(), want);
    assert!(older);
    let (got, older) = page::before(&path, convo_fold, last, 1000).unwrap();
    assert_eq!(got.len(), all.len() - 1);
    assert!(!older, "the page reached the record's start");

    let answer = all.iter().find(|m| m.role == ConvoRole::Assistant).unwrap();
    let full = page::expand(&path, convo_fold, answer.seq, None).unwrap().unwrap();
    assert_eq!((full.seq, full.role), (answer.seq, answer.role));
    assert!(page::expand(&path, convo_fold, u64::MAX >> 1, None).unwrap().is_none(), "past the end");
    let _ = std::fs::remove_dir_all(&d);
}
