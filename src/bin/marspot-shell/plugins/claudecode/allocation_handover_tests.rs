use super::Handover;

#[test]
fn a_handed_switch_holds_one_slot_per_pane_until_made_or_its_scan_is_acted_on() {
    let mut h = Handover::default();
    let one = h.hand([1, 2]);
    let two = h.hand([2, 3]);
    assert_eq!((one, two, h.len()), (1, 2, 3), "pane 2 handed twice holds one slot");
    h.settle(0);
    assert_eq!(h.len(), 3, "nothing acted on yet");
    h.made(3);
    assert_eq!(h.len(), 2);
    h.settle(one);
    assert_eq!(h.len(), 1, "pane 1 held back by the main thread holds nothing; pane 2 was handed again later");
    h.settle(two);
    assert_eq!(h.len(), 0);
}
