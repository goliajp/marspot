//! The watch on real files in a scratch directory, linked the way the
//! profiles link the shared file.

use super::decide::Seen;
use super::watch::{Entry, Watch};
use super::*;
use std::time::Instant;

const OPUS: &str = "{\n  \"model\": \"opus\",\n  \"theme\": \"dark\"\n}\n";
const FABLE: &str = "{\n  \"model\": \"fable\",\n  \"theme\": \"dark\"\n}\n";
const LIGHT: &str = "{\n  \"model\": \"opus\",\n  \"theme\": \"light\"\n}\n";

/// A shared file holding `text` and a profile directory whose
/// settings.json links to it; the shared file's canonical path.
fn shared_file(tag: &str, text: &str) -> (PathBuf, PathBuf) {
    let d = std::env::temp_dir().join(format!("marspot-cc-model-{tag}-{}", marspot_peer::rand::hex(6)));
    std::fs::create_dir_all(d.join("shared")).unwrap();
    std::fs::create_dir_all(d.join("profile-1")).unwrap();
    let file = d.join("shared/settings.json");
    std::fs::write(&file, text).unwrap();
    std::os::unix::fs::symlink(&file, d.join("profile-1/settings.json")).unwrap();
    (d.join("profile-1/settings.json"), file.canonicalize().unwrap())
}

/// What a writer that replaces the file by rename does, through the link.
fn replace(link: &Path, text: &str) {
    let real = link.canonicalize().unwrap();
    let tmp = real.with_extension("json.new");
    std::fs::write(&tmp, text).unwrap();
    std::fs::rename(&tmp, &real).unwrap();
}

fn read(file: &Path) -> String {
    std::fs::read_to_string(file).unwrap()
}

#[test]
fn a_changed_model_is_said_and_never_written_back() {
    let (link, file) = shared_file("said", OPUS);
    let mut e = Entry::of(file.clone());
    replace(&link, FABLE);
    e.look();
    assert_eq!(read(&file), FABLE);
    assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "the link is still a link");
    let told = take_notices();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("fable"), "{told:?}");
    // a removed model key stays removed
    replace(&link, "{\n  \"theme\": \"dark\"\n}\n");
    e.look();
    assert_eq!(read(&file), "{\n  \"theme\": \"dark\"\n}\n");
    assert_eq!(take_notices().len(), 1);
    e.look();
    assert!(take_notices().is_empty(), "the same text again is no change");
}

#[test]
fn an_unreadable_file_is_never_acted_from() {
    let (link, file) = shared_file("unreadable", OPUS);
    std::fs::write(&file, [0xff, 0xfe, b'{']).unwrap();
    let mut e = Entry::of(file.clone());
    assert_eq!(e.seen, Seen::Unreadable);
    replace(&link, FABLE);
    e.look();
    assert_eq!(read(&file), FABLE, "nothing is known to go back to");
    assert!(take_notices().is_empty());
}

#[test]
fn a_truncated_file_is_waited_out_and_nothing_is_written() {
    let (_link, file) = shared_file("truncate", OPUS);
    let mut e = Entry::of(file.clone());
    // the look lands between the truncate and the write
    std::fs::write(&file, "").unwrap();
    e.look();
    assert_eq!(read(&file), "", "nothing is written over a file caught half way");
    assert_eq!(e.seen, Seen::of_text(OPUS.into()), "the last whole text is kept");
    std::fs::write(&file, FABLE).unwrap();
    e.look();
    assert_eq!(read(&file), FABLE);
}

#[test]
fn a_write_that_completes_within_the_settle_is_read_whole() {
    let (_link, file) = shared_file("settle", OPUS);
    let mut e = Entry::of(file.clone());
    std::fs::write(&file, "").unwrap();
    let writer = {
        let file = file.clone();
        marspot_term::threads::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            std::fs::write(&file, LIGHT).unwrap();
        })
    };
    e.look();
    writer.join().unwrap();
    assert_eq!(e.seen, Seen::of_text(LIGHT.into()), "the look read again until the text was whole");
    assert_eq!(take_notices().len(), 1, "and said the other key changed");
}

#[test]
fn marspots_own_writes_are_not_said_and_are_remembered_once() {
    let (link, file) = shared_file("own", OPUS);
    let mut e = Entry::of(file.clone());
    crate::plugins::claudecode::write_through_symlink(&file, LIGHT).unwrap();
    e.look();
    assert!(take_notices().is_empty());
    assert_eq!(e.seen, Seen::of_text(LIGHT.into()));
    // the same text from someone else later is a change like any other
    replace(&link, OPUS);
    e.look();
    take_notices();
    replace(&link, LIGHT);
    e.look();
    assert_eq!(take_notices().len(), 1, "no longer taken for marspot's");
}

#[test]
fn writes_to_files_not_watched_are_not_remembered_as_marspots() {
    let (_link, file) = shared_file("unwatched", OPUS);
    let other = file.with_file_name("config.toml");
    let write_others = || {
        for i in 0..OWN_CAP + 4 {
            crate::plugins::claudecode::write_through_symlink(&other, &format!("n = {i}\n")).unwrap();
        }
    };
    write_others();
    assert!(shared().own.is_empty(), "nothing remembered before the file is watched");
    let mut e = Entry::of(file.clone());
    crate::plugins::claudecode::write_through_symlink(&file, LIGHT).unwrap();
    write_others();
    e.look();
    assert!(take_notices().is_empty(), "the watched file's own write was not pushed out");
}

#[test]
fn the_watch_says_a_changed_model_within_a_second_and_leaves_it() {
    let (link, file) = shared_file("watch", OPUS);
    let _w = Watch::start(vec![file.clone()]).expect("a watch");
    let t0 = Instant::now();
    replace(&link, FABLE);
    let mut told = take_notices();
    while told.is_empty() && t0.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(20));
        told = take_notices();
    }
    assert!(t0.elapsed() < Duration::from_secs(1), "{:?}", t0.elapsed());
    assert_eq!(told.len(), 1, "{told:?}");
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(read(&file), FABLE);
}

/// A writer that truncates and then writes, many times over, under the
/// whole watch: the file never ends empty or short of a key.
#[test]
fn the_watch_never_leaves_a_truncating_writer_with_an_empty_or_short_file() {
    let (_link, file) = shared_file("truncating", OPUS);
    let _w = Watch::start(vec![file.clone()]).expect("a watch");
    for i in 0..40 {
        let text = format!("{{\n  \"model\": \"opus\",\n  \"theme\": \"dark\",\n  \"n\": {i}\n}}\n");
        let mut f = std::fs::OpenOptions::new().write(true).truncate(true).open(&file).unwrap();
        std::thread::sleep(Duration::from_millis(5));
        std::io::Write::write_all(&mut f, text.as_bytes()).unwrap();
        drop(f);
        std::thread::sleep(Duration::from_millis(15));
    }
    std::thread::sleep(Duration::from_millis(400));
    let last = "{\n  \"model\": \"opus\",\n  \"theme\": \"dark\",\n  \"n\": 39\n}\n";
    assert_eq!(read(&file), last);
}

#[test]
fn a_test_never_watches_the_shared_settings() {
    assert!(std::env::var_os(ENV_TEST_FILE).is_none(), "the test runner does not name a file");
    assert_eq!(watch::files(), Vec::<PathBuf>::new());
}
