use super::*;
use madcawl_wire::display::{self, PxRect};
use madcawl_wire::{atlas, tag, Range};

const KIND: u16 = host::kind::HELLO;

fn answer(min: u32, cur: u32, version: Option<u32>) -> Frame {
    Hello { range: Range::new(min, cur), role: Some(host::role::DISPLAY), version }.frame(KIND)
}

#[test]
fn a_hello_answer_agrees_or_says_which_side_is_too_old() {
    let ours = Range::new(1, 2);
    assert_eq!(hello_answer(&answer(1, 1, Some(1)), KIND, ours), Ok(1));
    assert_eq!(hello_answer(&answer(2, 5, Some(2)), KIND, ours), Ok(2));
    assert_eq!(hello_answer(&answer(0, 0, None), KIND, Range::new(1, 1)), Err(Unspoken::TooOld(Some(Range::new(0, 0)))));
    assert_eq!(hello_answer(&answer(3, 4, None), KIND, ours), Err(Unspoken::TooNew(Range::new(3, 4))));
}

#[test]
fn web_pane_a_pixel_only_content_process_is_out_of_range() {
    assert_eq!(hello_answer(&answer(2, 3, None), KIND, DISPLAY_RANGE), Err(Unspoken::TooOld(Some(Range::new(2, 3)))));
    assert_eq!(hello_answer(&answer(2, 4, Some(4)), KIND, DISPLAY_RANGE), Ok(4));
}

#[test]
fn a_host_from_before_the_hello_is_too_old_and_a_bad_answer_is_not_taken() {
    let ours = Range::new(1, 1);
    let refusal = Frame::new(host::kind::ERROR).num(tag::CODE, 6).str(tag::TEXT, "unknown request kind");
    assert_eq!(hello_answer(&refusal, KIND, ours), Err(Unspoken::TooOld(None)));
    assert!(matches!(hello_answer(&Frame::new(999), KIND, ours), Err(Unspoken::Bad(_))));
    // ranges that meet, but the answer names no version or another one
    assert!(matches!(hello_answer(&answer(1, 1, None), KIND, ours), Err(Unspoken::Bad(_))));
    let missing_cur = Frame::new(KIND).num(tag::MIN, 1);
    assert!(matches!(hello_answer(&missing_cur, KIND, ours), Err(Unspoken::Bad(_))));
}

fn surface(epoch: u64) -> ListSurface {
    let a = atlas::Header::needed(256, 1);
    ListSurface { epoch, scale: 100, width: 100, height: 50, lists: vec![1 << 16, 1 << 16], atlases: [a, a] }
}

fn commit(epoch: u64, seq: u64, buffer: u32) -> Commit {
    Commit { epoch, seq, buffer, dirty: PxRect { x: 0, y: 0, w: 100, h: 50 }, doc_width: 100, doc_height: 500, scroll_x: 0, scroll_y: 0 }
}

fn marked(seq: u64) -> impl Fn(usize) -> u64 {
    move |_| seq
}

#[test]
fn web_pane_a_list_shown_is_held_until_a_later_one_is_shown() {
    let mut c = Commits::new(surface(5));
    let one = commit(5, 1, 0);
    assert_eq!(c.take(&one.frame(), marked(1)), Verdict::Take(one));
    assert_eq!(c.shown(&one), None, "nothing shown before");
    let two = commit(5, 2, 1);
    assert_eq!(c.take(&two.frame(), marked(2)), Verdict::Take(two));
    assert_eq!(c.shown(&two), Some(1), "the list replaced goes back once the new one is shown");
    let refused = c.take(&commit(5, 3, 1).frame(), marked(3));
    assert_eq!(refused, Verdict::Refused { why: "the list being shown", close: false });
}

#[test]
fn web_pane_every_out_of_range_list_commit_is_refused_and_three_in_a_row_close() {
    let mut c = Commits::new(surface(5));
    let first = commit(5, 4, 0);
    assert_eq!(c.take(&first.frame(), marked(4)), Verdict::Take(first));
    c.shown(&first);
    let refused = |v: Verdict| match v {
        Verdict::Refused { why, close } => (why, close),
        other => panic!("taken: {other:?}"),
    };
    assert_eq!(refused(c.take(&commit(5, 4, 1).frame(), marked(4))), ("sequence not after the last", false));
    assert_eq!(refused(c.take(&commit(5, 5, 0).frame(), marked(5))), ("the list being shown", false));
    assert_eq!(refused(c.take(&commit(5, 6, 2).frame(), marked(6))), ("no such buffer", true));
    let mut c = Commits::new(surface(5));
    let mut wide = commit(5, 1, 1);
    wide.dirty = PxRect { x: 1, y: 0, w: 100, h: 50 };
    assert_eq!(refused(c.take(&wide.frame(), marked(1))).0, "dirty rectangle outside the view");
    let mut tall = commit(5, 1, 1);
    tall.doc_height = display::MAX_DOC + 1;
    assert_eq!(refused(c.take(&tall.frame(), marked(1))).0, "document size out of range");
    assert_eq!(refused(c.take(&commit(5, 1, 0).frame(), marked(0))), ("list not marked written", true));
}

#[test]
fn web_pane_a_list_that_fails_the_compositor_counts_and_a_good_one_clears_the_count() {
    let mut c = Commits::new(surface(5));
    for seq in 1..=2 {
        assert!(matches!(c.take(&commit(5, seq, 0).frame(), marked(seq)), Verdict::Take(_)));
        assert_eq!(c.refuse("bad list"), Verdict::Refused { why: "bad list", close: false });
    }
    let good = commit(5, 3, 1);
    assert_eq!(c.take(&good.frame(), marked(3)), Verdict::Take(good));
    c.shown(&good);
    assert!(matches!(c.take(&commit(5, 4, 0).frame(), marked(4)), Verdict::Take(_)));
    assert_eq!(c.refuse("bad list"), Verdict::Refused { why: "bad list", close: false });
    let mut f = commit(5, 5, 0).frame();
    f.fields.retain(|(t, _)| *t != tag::DIRTY);
    assert_eq!(c.take(&f, marked(5)), Verdict::Refused { why: "malformed", close: false });
    assert_eq!(c.take(&commit(5, 5, 7).frame(), marked(5)), Verdict::Refused { why: "no such buffer", close: true });
}

#[test]
fn an_earlier_surfaces_commit_and_unknown_kinds_are_passed_over() {
    let mut c = Commits::new(surface(5));
    assert_eq!(c.take(&commit(4, 1, 0).frame(), marked(1)), Verdict::Pass);
    assert_eq!(c.take(&Frame::new(77).num(1, 1), marked(1)), Verdict::Pass);
    for seq in 1..=3 {
        assert_eq!(c.take(&commit(4, seq, 0).frame(), marked(seq)), Verdict::Pass);
    }
    assert_eq!(c.take(&commit(5, 1, 0).frame(), marked(1)), Verdict::Take(commit(5, 1, 0)));
}

#[test]
fn the_page_fills_the_pane_in_whole_css_px() {
    assert_eq!(page_size(1001.0, 701.0, 100), Some(((1001, 701), (1001, 701))));
    assert_eq!(page_size(1001.0, 701.0, 200), Some(((500, 350), (1000, 700))));
    assert_eq!(page_size(1.0, 701.0, 200), None);
    assert_eq!(page_size(f64::NAN, 10.0, 100), None);
    assert_eq!(page_size(40000.0, 10.0, 100), None);
}
