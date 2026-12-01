//! Writing messages, with every cap applied.

use super::*;
use crate::caps::{self, Limit, cut_bytes};
use crate::convo::ConvoMsg;
use crate::wire::{self, Body, put_frame};

/// What a body may hold besides its messages.
const MSG_BUDGET: usize = wire::MAX_BODY - 4096;

fn cursor_body(c: Cursor) -> Body {
    let mut b = Body::default();
    b.uint_nz(T_A, c.epoch);
    b.uint_nz(T_B, c.rev);
    b
}

/// The newest of `msgs` (oldest first) that fit both `count` and one
/// frame under `limit`; whether any were left out.
fn newest_fitting(msgs: &[ConvoMsg], count: usize, limit: Limit) -> (&[ConvoMsg], bool) {
    let mut start = msgs.len().saturating_sub(count);
    let mut used = 0;
    for i in (start..msgs.len()).rev() {
        used += msgs[i].encoded_len(limit);
        if used > MSG_BUDGET {
            start = i + 1;
            break;
        }
    }
    (&msgs[start..], start > 0)
}

fn put_msgs(b: &mut Body, msgs: &[ConvoMsg], limit: Limit) {
    for m in msgs {
        let mut inner = Body::default();
        m.encode(&mut inner, limit);
        b.nested(T_MSG, &inner);
    }
}

fn session(b: &mut Body, s: &str) {
    b.text(T_SESSION, cut_bytes(s, caps::SESSION_ID_BYTES));
}

/// Append `m` to `out` as one frame (a large `ConvoDelta` as several),
/// with every cap applied.
pub fn encode(m: &Msg, out: &mut Vec<u8>) {
    let mut b = Body::default();
    let t = match m {
        Msg::Hello {
            min_compat,
            current,
        } => {
            b.uint(T_A, u64::from(*min_compat));
            b.uint(T_B, u64::from(*current));
            ty::HELLO
        }
        Msg::Subscribe {
            coll,
            session: s,
            cursor,
        } => {
            b.uint(T_A, coll.wire());
            session(&mut b, s);
            if let Some(c) = cursor {
                b.nested(T_CURSOR, &cursor_body(*c));
            }
            ty::SUBSCRIBE
        }
        Msg::Unsubscribe { coll, session: s } => {
            b.uint(T_A, coll.wire());
            session(&mut b, s);
            ty::UNSUBSCRIBE
        }
        Msg::ConvoRead {
            req,
            session: s,
            before,
            limit,
            expand,
        } => {
            b.uint(T_REQ, *req);
            session(&mut b, s);
            b.opt_uint(T_BEFORE, *before);
            b.uint_nz(T_LIMIT, u64::from(*limit));
            b.opt_uint(T_EXPAND, *expand);
            ty::CONVO_READ
        }
        Msg::PanesSnapshot { cursor, rows } | Msg::PanesDelta { cursor, rows, .. } => {
            b.nested(T_CURSOR, &cursor_body(*cursor));
            for r in rows.iter().take(caps::PANES) {
                let mut inner = Body::default();
                r.encode(&mut inner);
                b.nested(T_ROW, &inner);
            }
            if let Msg::PanesDelta { gone, .. } = m {
                gone.iter()
                    .take(caps::PANES)
                    .for_each(|g| b.uint(T_GONE, *g));
                ty::PANES_DELTA
            } else {
                ty::PANES_SNAPSHOT
            }
        }
        Msg::ConvoSnapshot {
            session: s,
            cursor,
            msgs,
            older,
        } => {
            session(&mut b, s);
            b.nested(T_CURSOR, &cursor_body(*cursor));
            let (kept, cut) = newest_fitting(msgs, caps::PAGE, Limit::Default);
            put_msgs(&mut b, kept, Limit::Default);
            b.flag(T_OLDER, *older || cut);
            ty::CONVO_SNAPSHOT
        }
        Msg::ConvoDelta {
            session: s,
            cursor,
            msgs,
        } => return delta(s, *cursor, msgs, out),
        Msg::ConvoPage {
            req,
            session: s,
            msgs,
            older,
            expanded,
        } => {
            let limit = if *expanded {
                Limit::Expanded
            } else {
                Limit::Default
            };
            let count = if *expanded { 1 } else { caps::PAGE };
            b.uint(T_REQ, *req);
            session(&mut b, s);
            let (kept, cut) = newest_fitting(msgs, count, limit);
            put_msgs(&mut b, kept, limit);
            b.flag(T_OLDER, *older || cut);
            b.flag(T_EXPANDED, *expanded);
            ty::CONVO_PAGE
        }
        Msg::Refused { req, code, text } => {
            b.uint(T_REQ, *req);
            b.uint(T_A, *code);
            b.text(T_TEXT, cut_bytes(caps::first_line(text), caps::LINE_BYTES));
            ty::REFUSED
        }
        Msg::Unknown { .. } => return,
    };
    put_frame(out, t, &b);
}

fn delta(s: &str, cursor: Option<Cursor>, msgs: &[ConvoMsg], out: &mut Vec<u8>) {
    let mut rest = msgs;
    loop {
        let mut n = 0;
        let mut used = 0;
        while n < rest.len()
            && n < caps::DELTA_MSGS
            && (n == 0 || used + rest[n].encoded_len(Limit::Default) <= MSG_BUDGET)
        {
            used += rest[n].encoded_len(Limit::Default);
            n += 1;
        }
        let last = n == rest.len();
        let mut b = Body::default();
        session(&mut b, s);
        if let (true, Some(c)) = (last, cursor) {
            b.nested(T_CURSOR, &cursor_body(c));
        }
        put_msgs(&mut b, &rest[..n], Limit::Default);
        put_frame(out, ty::CONVO_DELTA, &b);
        if last {
            return;
        }
        rest = &rest[n..];
    }
}
