use super::{hand_to_new_core, ShellWindow};

fn windows(keys: &[u64]) -> Vec<ShellWindow> {
    keys.iter()
        .enumerate()
        .map(|(slot, &key)| {
            let mut w = ShellWindow::new(slot as u32 + 1, slot);
            w.key = key;
            w
        })
        .collect()
}

/// A crash respawn boots on the window that raised it, here the second,
/// while the new core gives its boot window record 0: the old keys name
/// other windows' records under the new core, so none may be written
/// down at a close until the new core names its own.
#[test]
fn a_new_core_takes_every_old_key_away() {
    let mut ws = windows(&[11, 22, 33]);
    hand_to_new_core(&mut ws, 1);
    assert!(ws.iter().all(|w| w.key == 0), "no old key survives a swap");
    assert_eq!(ws.iter().map(|w| w.announce_owed).collect::<Vec<_>>(), vec![true, false, true]);
    for w in &ws {
        assert_eq!(w.close_marks().0, 0, "a close in the gap writes nothing down");
    }
}

/// The new core's key is what a close writes down once it has said.
#[test]
fn a_key_the_new_core_gave_is_written_down() {
    let mut ws = windows(&[11, 22]);
    hand_to_new_core(&mut ws, 0);
    ws[0].key = 77;
    assert_eq!(ws[0].close_marks(), (77, Some(0)));
}

/// A window the core was never told of keeps its slot: the core still
/// holds its record at that slot, and closing up would hand that record
/// to the next window it is told of.
#[test]
fn a_window_still_owed_to_the_core_keeps_its_slot() {
    let mut ws = windows(&[11, 22, 33]);
    hand_to_new_core(&mut ws, 0);
    assert_eq!(ws[1].close_marks(), (0, None));
    ws[1].announce_owed = false;
    assert_eq!(ws[1].close_marks(), (0, Some(1)), "told: it closes up, with no key to write");
}

/// A window the core knows closes up its slot and writes its key.
#[test]
fn a_told_window_closes_up_and_writes_its_key() {
    let ws = windows(&[11, 22]);
    assert_eq!(ws[1].close_marks(), (22, Some(1)));
}
