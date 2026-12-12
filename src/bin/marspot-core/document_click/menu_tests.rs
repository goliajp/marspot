//! A right click on an agent's styled label opens the menu the shell's
//! answer calls for: the link menu for a target, the pane's own for none.

use super::region::tests::{LINK, RESET};
use super::*;
use crate::boot_assembly_tests::Sandbox;
use crate::helper_strip::host_tests::{app, frame};

/// The middle of cell (`col`, `row`) of window 0's first pane.
fn point(app: &CoreApp, col: u16, row: u16) -> (f64, f64) {
    let l = &app.windows[0].layout;
    let (cw, ch) = app.renderer.cell_dims();
    let g = marspot::layout::cell_grid(&l.cells[0], l.cell_title_h, l.padding, cw, ch);
    (g.x + (f64::from(col) + 0.5) * g.w, g.row_top(row) + g.h * 0.5)
}

/// The ids of the document requests sent to the shell, oldest first.
fn asked(app: &mut CoreApp) -> Vec<i64> {
    let asked = app.pending_to_shell.iter().filter(|(t, _)| *t == MsgType::DocumentLinkRequest);
    let ids = asked
        .map(|(_, p)| marspot_json::parse(std::str::from_utf8(p).unwrap()).unwrap().get("id").and_then(Value::i64).unwrap())
        .collect();
    app.pending_to_shell.clear();
    ids
}

fn answer(app: &mut CoreApp, id: i64, path: Option<&str>) {
    let path = path.map_or(Value::Null, Value::from);
    app.document_menu(&obj([("id", Value::from(id)), ("path", path)]).to_json());
}

fn right_click(app: &mut CoreApp, col: u16, row: u16) {
    win!(app, 0).context_menu = None;
    let (x, y) = point(app, col, row);
    app.mouse_right_down(0, x, y, Modifiers::default());
}

fn menu(app: &CoreApp) -> Option<(Vec<String>, Option<String>, ContextRegion)> {
    let m = app.windows[0].context_menu.as_ref()?;
    Some((m.items.iter().map(|i| i.label.clone()).collect(), m.link.as_ref().map(|l| l.text.clone()), m.region))
}

#[test]
fn document_click_a_right_click_on_a_resolved_label_opens_the_link_menu_and_an_unresolved_one_the_pane_menu() {
    let sb = Sandbox::new();
    let (mut app, mut s) = app(&sb);
    frame(&mut app, &mut s, format!("\x1b[2;1H我已写好{LINK}实施方案{RESET}，正在").as_bytes());
    app.pane_agent_tui.insert(s.sid, true);
    let target = "/tmp/project/.dev/rfcs/20261212-vis.md";
    let link = LinkContext { kind: marspot::grid_links::LinkKind::File, text: target.into(), target: None, declared: true };
    let link_items: Vec<String> = link_menu_items_for(&link).into_iter().map(|i| i.label).collect();
    let pane_items: Vec<String> =
        app.build_menu_items(0, ContextRegion::Pane(0)).into_iter().map(|i| i.label).collect();

    // the plain text before the label opens the pane's menu at once
    right_click(&mut app, 2, 1);
    assert_eq!(asked(&mut app), []);
    assert_eq!(menu(&app), Some((pane_items.clone(), None, ContextRegion::Pane(0))));

    // the label asks the shell, and the menu waits for the answer
    right_click(&mut app, 9, 1);
    let ids = asked(&mut app);
    assert_eq!(ids.len(), 1, "one request");
    assert_eq!(menu(&app), None, "no menu before the answer");
    // the release of the right button asks nothing more
    let (x, y) = point(&app, 9, 1);
    app.release_document_click(0, app.windows[0].window_id, x, y);
    assert_eq!(asked(&mut app), []);
    answer(&mut app, ids[0] + 1, Some(target));
    assert_eq!(menu(&app), None, "an answer to another request opens nothing");
    answer(&mut app, ids[0], Some(target));
    assert_eq!(menu(&app), Some((link_items, Some(target.into()), ContextRegion::Pane(0))), "the link menu");

    // no target: the pane's own menu
    right_click(&mut app, 12, 1);
    let ids = asked(&mut app);
    assert_eq!(ids.len(), 1);
    answer(&mut app, ids[0], None);
    assert_eq!(menu(&app), Some((pane_items.clone(), None, ContextRegion::Pane(0))), "the pane menu");

    // a pane with no agent on screen never asks
    app.pane_agent_tui.insert(s.sid, false);
    right_click(&mut app, 9, 1);
    assert_eq!(asked(&mut app), []);
    assert_eq!(menu(&app), Some((pane_items, None, ContextRegion::Pane(0))));
}

/// The shell may never answer (an old shell during an image swap, a
/// restarting one, a lost frame): the pane's own menu opens at the
/// deadline, and an answer after that opens nothing.
#[test]
fn document_click_a_right_click_with_no_answer_opens_the_pane_menu_at_its_deadline() {
    let sb = Sandbox::new();
    let (mut app, mut s) = app(&sb);
    frame(&mut app, &mut s, format!("\x1b[2;1H我已写好{LINK}实施方案{RESET}，正在").as_bytes());
    app.pane_agent_tui.insert(s.sid, true);
    let pane_items: Vec<String> =
        app.build_menu_items(0, ContextRegion::Pane(0)).into_iter().map(|i| i.label).collect();
    assert_eq!(app.document_click_wait(Instant::now()), None, "nothing waits before a click");

    right_click(&mut app, 9, 1);
    let ids = asked(&mut app);
    let wait = app.document_click_wait(Instant::now()).expect("the loop wakes for the deadline");
    assert!(wait <= MENU_WAIT, "{wait:?}");
    app.expire_document_click();
    assert_eq!(menu(&app), None, "nothing before the deadline");

    app.document_click.as_mut().unwrap().deadline = Some(Instant::now());
    app.expire_document_click();
    assert_eq!(menu(&app), Some((pane_items, None, ContextRegion::Pane(0))), "the pane menu at the deadline");
    assert_eq!(app.document_click_wait(Instant::now()), None, "nothing waits after it");

    // the late answer does not replace the menu that opened
    win!(app, 0).context_menu = None;
    answer(&mut app, ids[0], Some("/tmp/project/a.md"));
    assert_eq!(menu(&app), None, "a late answer opens nothing");
}

/// A newer right click or a key typed while the answer is on its way
/// wins: the answer to the older click opens nothing.
#[test]
fn document_click_a_new_right_click_or_a_key_drops_the_click_waiting_for_its_answer() {
    use marspot::input::{KeyState, KeyText, LogicalKey};
    let sb = Sandbox::new();
    let (mut app, mut s) = app(&sb);
    frame(&mut app, &mut s, format!("\x1b[2;1H我已写好{LINK}实施方案{RESET}，正在").as_bytes());
    app.pane_agent_tui.insert(s.sid, true);
    let target = "/tmp/project/a.md";

    // a right click elsewhere opens the pane menu; the older answer keeps it
    right_click(&mut app, 9, 1);
    let first = asked(&mut app);
    right_click(&mut app, 2, 1);
    let shown = menu(&app);
    assert!(shown.as_ref().is_some_and(|(_, link, _)| link.is_none()), "{shown:?}");
    answer(&mut app, first[0], Some(target));
    assert_eq!(menu(&app), shown, "the older answer replaces nothing");
    assert!(app.document_click.is_none());

    // a key typed after the click: the answer opens no menu
    right_click(&mut app, 9, 1);
    let ids = asked(&mut app);
    let press = MarspotKeyEvent {
        state: KeyState::Pressed,
        logical: LogicalKey::Char('x'),
        text: Some(KeyText::from('x')),
        ..Default::default()
    };
    app.key_from_shell(app.windows[0].window_id, press, Modifiers::default());
    answer(&mut app, ids[0], Some(target));
    assert_eq!(menu(&app), None, "no menu after the key");
    assert_eq!(app.document_click_wait(Instant::now()), None);
}
