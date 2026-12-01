//! Reading messages: unknown types and tags skipped, lists bounded.

use super::*;
use crate::caps;
use crate::convo::ConvoMsg;
use crate::pane::PaneRow;
use crate::wire::{DecodeError, Fields, get_frame, text, uint, uint_as};

fn cursor_of(body: &[u8]) -> Result<Cursor, DecodeError> {
    let mut c = Cursor::default();
    for f in Fields::new(body) {
        let (tag, v) = f?;
        match tag {
            T_A => c.epoch = uint(v)?,
            T_B => c.rev = uint(v)?,
            _ => {}
        }
    }
    Ok(c)
}

/// The message at the start of `b` and the bytes it takes; `None` while
/// `b` holds only part of a frame.
pub fn decode(b: &[u8]) -> Result<Option<(Msg, usize)>, DecodeError> {
    let Some((t, body, used)) = get_frame(b)? else {
        return Ok(None);
    };
    Ok(Some((decode_body(t, body)?, used)))
}

fn decode_body(t: u16, body: &[u8]) -> Result<Msg, DecodeError> {
    // a later version's body may reuse these tags for other contents
    if !(ty::HELLO..=ty::CONVO_READ).contains(&t)
        && !(ty::PANES_SNAPSHOT..=ty::REFUSED).contains(&t)
    {
        return Ok(Msg::Unknown { ty: t });
    }
    let mut d = Decoded::default();
    for f in Fields::new(body) {
        let (tag, c) = f?;
        d.take(tag, c)?;
    }
    Ok(match t {
        ty::HELLO => Msg::Hello {
            min_compat: narrow(d.a)?,
            current: narrow(d.b)?,
        },
        ty::SUBSCRIBE => Msg::Subscribe {
            coll: Coll::of(d.a),
            session: d.session,
            cursor: d.cursor,
        },
        ty::UNSUBSCRIBE => Msg::Unsubscribe {
            coll: Coll::of(d.a),
            session: d.session,
        },
        ty::CONVO_READ => Msg::ConvoRead {
            req: d.req,
            session: d.session,
            before: d.before,
            limit: narrow(d.limit)?,
            expand: d.expand,
        },
        ty::PANES_SNAPSHOT => Msg::PanesSnapshot {
            cursor: d.cursor.unwrap_or_default(),
            rows: d.rows,
        },
        ty::PANES_DELTA => Msg::PanesDelta {
            cursor: d.cursor.unwrap_or_default(),
            rows: d.rows,
            gone: d.gone,
        },
        ty::CONVO_SNAPSHOT => Msg::ConvoSnapshot {
            session: d.session,
            cursor: d.cursor.unwrap_or_default(),
            msgs: d.msgs,
            older: d.older,
        },
        ty::CONVO_DELTA => Msg::ConvoDelta {
            session: d.session,
            cursor: d.cursor,
            msgs: d.msgs,
        },
        ty::CONVO_PAGE => Msg::ConvoPage {
            req: d.req,
            session: d.session,
            msgs: d.msgs,
            older: d.older,
            expanded: d.expanded,
        },
        ty::REFUSED => Msg::Refused {
            req: d.req,
            code: d.a,
            text: d.text,
        },
        ty => Msg::Unknown { ty },
    })
}

/// A list longer than any encoder writes is refused, so a small frame
/// cannot make the reader allocate many times its size.
fn push<T>(v: &mut Vec<T>, x: T, cap: usize) -> Result<(), DecodeError> {
    if v.len() == cap {
        return Err(DecodeError::TooLong);
    }
    v.push(x);
    Ok(())
}

fn narrow(v: u64) -> Result<u32, DecodeError> {
    u32::try_from(v).map_err(|_| DecodeError::BadNumber)
}

/// Every field any message has, read once whatever the type.
#[derive(Default)]
struct Decoded {
    a: u64,
    b: u64,
    session: String,
    cursor: Option<Cursor>,
    rows: Vec<PaneRow>,
    gone: Vec<u64>,
    msgs: Vec<ConvoMsg>,
    older: bool,
    expanded: bool,
    req: u64,
    text: String,
    before: Option<u64>,
    limit: u64,
    expand: Option<u64>,
}

impl Decoded {
    fn take(&mut self, tag: u64, c: &[u8]) -> Result<(), DecodeError> {
        match tag {
            T_A => self.a = uint(c)?,
            T_B => self.b = uint(c)?,
            T_SESSION => self.session = text(c)?,
            T_CURSOR => self.cursor = Some(cursor_of(c)?),
            T_ROW => push(&mut self.rows, PaneRow::decode(c)?, caps::PANES)?,
            T_GONE => push(&mut self.gone, uint(c)?, caps::PANES)?,
            T_MSG => push(&mut self.msgs, ConvoMsg::decode(c)?, caps::DELTA_MSGS)?,
            T_OLDER => self.older = uint(c)? != 0,
            T_EXPANDED => self.expanded = uint(c)? != 0,
            T_REQ => self.req = uint(c)?,
            T_TEXT => self.text = text(c)?,
            T_BEFORE => self.before = Some(uint(c)?),
            T_LIMIT => self.limit = uint_as::<u32>(c)?.into(),
            T_EXPAND => self.expand = Some(uint(c)?),
            _ => {}
        }
        Ok(())
    }
}
