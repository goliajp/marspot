//! The core's side of the version handover: it says its own line after
//! the handshake, and shows the hint only for a line that is not its own.

use marspot::shell_proto::decode_version_line;
use marspot::ui::components::version_hint;

use super::*;
use crate::boot_assembly_tests::Sandbox;
use crate::context_menu::menu_pick::tests::app_of;

fn hint() -> Option<String> {
    version_hint::with_text(str::to_string)
}

#[test]
fn the_core_says_its_version_after_the_ack() {
    version_hint::clear();
    let sb = Sandbox::new();
    let mut app = app_of(&sb, &[]);
    let mut acks = Vec::new();
    app.hello(PROTO_VERSION, &mut acks);
    let types: Vec<MsgType> = acks.iter().map(|a| a.0).collect();
    assert_eq!(types, [MsgType::HelloAck, MsgType::CoreVersion]);
    assert_eq!(decode_version_line(&acks[1].1).unwrap(), marspot::version_line());
}

#[test]
fn a_version_handed_over_puts_the_hint_up_and_asks_for_the_frame() {
    version_hint::clear();
    let sb = Sandbox::new();
    let mut app = app_of(&sb, &[]);
    win!(app, 0).needs_render = false;
    app.version_from("0.23.0 (core 0.12.900)");
    assert!(win!(app, 0).needs_render, "the hint waits for a frame nothing else asks for");
    assert_eq!(hint(), Some(format!("0.23.0 (core 0.12.900) -> {}", marspot::version_line())));
}

#[test]
fn a_restart_on_the_same_version_shows_nothing() {
    version_hint::clear();
    let sb = Sandbox::new();
    let mut app = app_of(&sb, &[]);
    win!(app, 0).needs_render = false;
    app.version_from(&marspot::version_line());
    assert!(!win!(app, 0).needs_render);
    assert_eq!(hint(), None);
    assert_eq!(version_hint::wait(Instant::now()), None, "and nothing wakes the loop for it");
}
