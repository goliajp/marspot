use super::*;
use crate::wire::{Body, put_frame, put_varint};

fn round(m: &Msg) -> Vec<Msg> {
    let mut out = Vec::new();
    encode(m, &mut out);
    let mut got = Vec::new();
    let mut at = 0;
    while at < out.len() {
        let (msg, used) = decode(&out[at..]).unwrap().expect("a whole frame");
        got.push(msg);
        at += used;
    }
    got
}

fn msg(seq: u64, role: Role, text: &str) -> ConvoMsg {
    ConvoMsg {
        seq,
        role,
        at: 1_700_000_000,
        text: text.into(),
        tool: String::new(),
        call_id: String::new(),
        status: None,
        truncated: false,
        full_len: 0,
    }
}

fn row(id: u64) -> PaneRow {
    PaneRow {
        id,
        window: 1,
        parent: Some(3),
        order: 2,
        name: "build".into(),
        title: "cargo".into(),
        kind: PaneKind::Agent,
        agent: 1,
        state: PaneState::NeedsDesk(DeskReason::Login),
        badges: vec![Badge {
            text: "P2".into(),
            rgba: 0x11223344,
        }],
        session: "c0ffee".into(),
        rev: 9,
    }
}

#[test]
fn every_message_round_trips() {
    let call = ConvoMsg {
        tool: "Bash".into(),
        call_id: "c1".into(),
        status: Some(CallStatus::Refused),
        ..msg(5, Role::ToolCall, "ls")
    };
    let cases = vec![
        Msg::Hello {
            min_compat: 1,
            current: 3,
        },
        Msg::Subscribe {
            coll: Coll::Convo,
            session: "s-1".into(),
            cursor: Some(Cursor { epoch: 4, rev: 77 }),
        },
        Msg::Subscribe {
            coll: Coll::Panes,
            session: String::new(),
            cursor: None,
        },
        Msg::Unsubscribe {
            coll: Coll::Other(42),
            session: "s".into(),
        },
        Msg::ConvoRead {
            req: 8,
            session: "s".into(),
            before: Some(0),
            limit: 50,
            expand: None,
        },
        Msg::ConvoRead {
            req: 9,
            session: "s".into(),
            before: None,
            limit: 0,
            expand: Some(1 << 40),
        },
        Msg::PanesSnapshot {
            cursor: Cursor { epoch: 1, rev: 2 },
            rows: vec![row(1), row(2)],
        },
        Msg::PanesDelta {
            cursor: Cursor { epoch: 1, rev: 3 },
            rows: vec![row(2)],
            gone: vec![1],
        },
        Msg::ConvoSnapshot {
            session: "s".into(),
            cursor: Cursor { epoch: 1, rev: 1 },
            msgs: vec![msg(1, Role::User, "hi"), call],
            older: true,
        },
        Msg::ConvoDelta {
            session: "s".into(),
            cursor: Some(Cursor { epoch: 1, rev: 2 }),
            msgs: vec![msg(9, Role::Assistant, "ok")],
        },
        Msg::ConvoPage {
            req: 3,
            session: "s".into(),
            msgs: vec![msg(2, Role::Notice, "compacted")],
            older: false,
            expanded: false,
        },
        Msg::Refused {
            req: 3,
            code: refusal::UNKNOWN_SESSION,
            text: "no such session".into(),
        },
    ];
    for m in &cases {
        assert_eq!(round(m), vec![m.clone()], "{m:?}");
    }
}

#[test]
fn a_reader_skips_types_and_tags_it_does_not_know() {
    let mut out = Vec::new();
    let mut future = Body::default();
    future.text(1, "from a later version");
    put_frame(&mut out, 900, &future);
    // a convo message with a tag from a later version inside it
    let mut inner = Body::default();
    inner.uint(1, 7);
    inner.uint(2, 2);
    inner.text(4, "answer");
    inner.text(99, "later field");
    let mut body = Body::default();
    body.text(3, "s");
    body.nested(7, &inner);
    body.uint(77, 1);
    put_frame(&mut out, 19, &body);

    let (first, used) = decode(&out).unwrap().unwrap();
    assert_eq!(first, Msg::Unknown { ty: 900 });
    let (second, _) = decode(&out[used..]).unwrap().unwrap();
    let Msg::ConvoDelta {
        msgs, cursor: None, ..
    } = second
    else {
        panic!("{second:?}")
    };
    assert_eq!(
        msgs,
        vec![ConvoMsg {
            at: 0,
            ..msg(7, Role::Assistant, "answer")
        }]
    );
}

#[test]
fn unknown_enum_values_are_kept_as_numbers() {
    let mut inner = Body::default();
    inner.uint(1, 1);
    inner.uint(2, 50);
    inner.uint(7, 60);
    let mut body = Body::default();
    body.nested(7, &inner);
    let mut out = Vec::new();
    put_frame(&mut out, 20, &body);
    let Msg::ConvoPage { msgs, .. } = decode(&out).unwrap().unwrap().0 else {
        panic!()
    };
    assert_eq!(
        (msgs[0].role, msgs[0].status),
        (Role::Other(50), Some(CallStatus::Other(60)))
    );
}

#[test]
fn the_caps_hold_whatever_the_producer_sent() {
    let long_answer = "a".repeat(20 * 1024);
    let lines: String = (0..100).map(|i| format!("line {i}\n")).collect();
    let msgs = vec![
        msg(1, Role::Assistant, &long_answer),
        msg(2, Role::ToolResult, &lines),
        msg(3, Role::ToolCall, "cargo test\nsecond line never shown"),
        msg(4, Role::Notice, &"n".repeat(2000)),
    ];
    let snap = Msg::ConvoSnapshot {
        session: "s".into(),
        cursor: Cursor::default(),
        msgs,
        older: false,
    };
    let Msg::ConvoSnapshot { msgs: got, .. } = round(&snap).remove(0) else {
        panic!()
    };
    assert_eq!(
        (got[0].text.len(), got[0].truncated, got[0].full_len),
        (caps::ANSWER_BYTES, true, 20 * 1024)
    );
    assert_eq!(got[1].text.lines().count(), caps::RESULT_LINES);
    assert!(got[1].truncated && got[1].full_len == lines.len() as u64);
    assert_eq!(
        (got[2].text.as_str(), got[2].truncated),
        ("cargo test", true)
    );
    assert_eq!(got[3].text.len(), caps::LINE_BYTES);

    let big = "r".repeat(100 * 1024);
    let page = Msg::ConvoPage {
        req: 1,
        session: "s".into(),
        msgs: vec![msg(2, Role::ToolResult, &big)],
        older: false,
        expanded: true,
    };
    let Msg::ConvoPage { msgs: got, .. } = round(&page).remove(0) else {
        panic!()
    };
    assert_eq!(
        (got[0].text.len(), got[0].full_len),
        (caps::RESULT_BYTES_EXPANDED, 100 * 1024)
    );
    let answer = "b".repeat(300 * 1024);
    let page = Msg::ConvoPage {
        req: 1,
        session: "s".into(),
        msgs: vec![msg(2, Role::Assistant, &answer)],
        older: false,
        expanded: true,
    };
    let Msg::ConvoPage { msgs: got, .. } = round(&page).remove(0) else {
        panic!()
    };
    assert_eq!(got[0].text.len(), caps::ANSWER_BYTES_EXPANDED);
}

#[test]
fn a_snapshot_keeps_the_newest_page_within_one_frame() {
    let many: Vec<_> = (0..80).map(|i| msg(i, Role::User, "x")).collect();
    let snap = Msg::ConvoSnapshot {
        session: "s".into(),
        cursor: Cursor::default(),
        msgs: many,
        older: false,
    };
    let Msg::ConvoSnapshot { msgs, older, .. } = round(&snap).remove(0) else {
        panic!()
    };
    assert_eq!((msgs.len(), msgs[0].seq, older), (caps::PAGE, 30, true));

    let huge: Vec<_> = (0..50)
        .map(|i| msg(i, Role::Assistant, &"z".repeat(16 * 1024)))
        .collect();
    let snap = Msg::ConvoSnapshot {
        session: "s".into(),
        cursor: Cursor::default(),
        msgs: huge,
        older: false,
    };
    let mut out = Vec::new();
    encode(&snap, &mut out);
    assert!(out.len() <= wire::MAX_BODY + 8, "one frame: {}", out.len());
    let Msg::ConvoSnapshot { msgs, older, .. } = decode(&out).unwrap().unwrap().0 else {
        panic!()
    };
    assert!(
        older && msgs.last().map(|m| m.seq) == Some(49) && msgs.len() < 50,
        "{}",
        msgs.len()
    );
}

#[test]
fn a_large_delta_is_split_and_only_its_last_part_moves_the_cursor() {
    let msgs: Vec<_> = (0..60)
        .map(|i| msg(i, Role::Assistant, &"d".repeat(16 * 1024)))
        .collect();
    let cursor = Some(Cursor { epoch: 2, rev: 60 });
    let parts = round(&Msg::ConvoDelta {
        session: "s".into(),
        cursor,
        msgs,
    });
    assert!(parts.len() >= 2, "{} parts", parts.len());
    let mut seqs = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        let Msg::ConvoDelta {
            cursor: c, msgs, ..
        } = p
        else {
            panic!()
        };
        assert_eq!(c.is_some(), i == parts.len() - 1);
        seqs.extend(msgs.iter().map(|m| m.seq));
    }
    assert_eq!(seqs, (0..60).collect::<Vec<_>>());
    let empty = round(&Msg::ConvoDelta {
        session: "s".into(),
        cursor,
        msgs: Vec::new(),
    });
    assert_eq!(
        empty,
        vec![Msg::ConvoDelta {
            session: "s".into(),
            cursor,
            msgs: Vec::new()
        }]
    );
}

#[test]
fn a_list_longer_than_any_encoder_writes_is_refused() {
    let mut body = Body::default();
    for g in 0..=caps::PANES as u64 {
        body.uint(6, g);
    }
    let mut out = Vec::new();
    put_frame(&mut out, 17, &body);
    assert_eq!(decode(&out), Err(DecodeError::TooLong));
}

#[test]
fn a_cut_stream_waits_and_bad_numbers_are_errors() {
    let mut out = Vec::new();
    encode(
        &Msg::Hello {
            min_compat: 1,
            current: 1,
        },
        &mut out,
    );
    assert_eq!(decode(&out[..out.len() - 1]), Ok(None));
    let mut body = Body::default();
    body.uint(1, u64::from(u32::MAX) + 1);
    let mut bad = Vec::new();
    put_frame(&mut bad, 1, &body);
    assert_eq!(decode(&bad), Err(DecodeError::BadNumber));
    let mut b = vec![1, 0];
    put_varint(&mut b, 3);
    b.extend_from_slice(&[1, 1, 0xff]);
    assert_eq!(
        decode(&b),
        Err(DecodeError::BadVarint),
        "a number field whose varint does not end"
    );
}

#[test]
fn versions_meet_at_the_highest_both_speak() {
    assert_eq!(negotiate((1, 3), (2, 5)), Some(3));
    assert_eq!(negotiate((1, 1), (1, 1)), Some(1));
    assert_eq!(negotiate((1, 2), (3, 4)), None);
    assert_eq!(
        negotiate((MIN_COMPAT, CURRENT), (MIN_COMPAT, CURRENT)),
        Some(CURRENT)
    );
}
