//! `helper.extend`: more minutes for a running helper, in the same pane
//! and conversation.  Of the panes only the one that started it may
//! ask (a process under no pane is not checked), and the budget stays within
//! [`MAX_BUDGET_MIN`] in all.  The helper is told once how much was
//! added and when it ends now; an extension arms its reminder for the
//! new end, and when that is already due the one message carries it.

use std::sync::{Arc, Mutex};

use marspot_peer::control::{ErrorCode, HelperExtend, Reject};
use marspot_peer::json::{Value, obj};

use super::Shared;
use super::budget::MAX_BUDGET_MIN;
use super::remind::{clock, tell_helper, words};
use super::table::{Event, Helper};
use crate::pane_control::helpers_port::Port;

/// Whether pane `caller` (None: from outside the panes) may give `h`,
/// called `name`, `minutes` more; why not, when it may not.
pub(super) fn may_extend(h: &Helper, name: &str, caller: Option<u64>, parent_name: &str, minutes: u32) -> Result<(), Reject> {
    if caller.is_some_and(|c| c != h.started.parent) {
        let why = format!("of the panes, only {parent_name}, the pane that started {name}, may extend it");
        return Err(Reject::new(ErrorCode::Disabled, why));
    }
    let has = h.budget_min();
    if has.saturating_add(minutes) > MAX_BUDGET_MIN {
        let left = MAX_BUDGET_MIN.saturating_sub(has);
        let why = format!("a helper's budget is {MAX_BUDGET_MIN} minutes in all at most; {name} has {has}, so at most {left} more can be added");
        return Err(Reject::new(ErrorCode::BadRequest, why));
    }
    Ok(())
}

/// What helper `h` is told of an extension by `minutes`, its budget now
/// ending at `end_ms`; `remind`: its reminder for that end is due too.
pub(super) fn told(h: &Helper, minutes: u32, end_ms: u64, now_ms: u64, remind: Option<&std::path::Path>) -> String {
    let mut text = format!("Your time budget was extended by {minutes} minutes, to {} minutes in all: it now ends at {}.", h.budget_min(), clock(end_ms));
    if let Some(result) = remind {
        text.push(' ');
        text.push_str(&words(end_ms, now_ms, result));
    }
    text
}

/// One extension at a time, so the cap is checked against the budget
/// the record then adds to.
static EXTENDING: Mutex<()> = Mutex::new(());

/// Give helper `sid`, called `name`, `minutes` more when pane `caller`
/// may; `parent_name`: the name of a pane.  The check and the record
/// are one step.
pub(super) fn add(s: &Shared, sid: u64, name: &str, caller: Option<u64>, parent_name: impl FnOnce(u64) -> String, minutes: u32) -> Result<Helper, Reject> {
    let _one = EXTENDING.lock().unwrap_or_else(|p| p.into_inner());
    let h = {
        let st = s.lock();
        if st.closing.contains(&sid) {
            return Err(Reject::new(ErrorCode::BadRequest, format!("{name} is being closed already")));
        }
        st.table.map.get(&sid).cloned()
    };
    let h = h.ok_or_else(|| Reject::new(ErrorCode::NoSuchPane, format!("{name} is not a helper")))?;
    may_extend(&h, name, caller, &parent_name(h.started.parent), minutes)?;
    s.record(sid, Event::Extended { minutes });
    s.table().map.get(&sid).cloned().ok_or_else(|| Reject::new(ErrorCode::NoSuchPane, format!("{name} stopped meanwhile")))
}

pub(super) fn extend(s: &Arc<Shared>, port: &mut Port, e: &HelperExtend) -> Result<Value, Reject> {
    let sid = port.target(&e.name)?;
    let name = port.full_name(sid);
    let h = add(s, sid, &name, port.caller(), |p| port.full_name(p), e.minutes)?;
    let now = super::records::now_ms();
    port.audit("helper.extend", sid, &format!("+{} min, {} in all", e.minutes, h.budget_min()), "extended");
    let mut v = obj([("name", name.into()), ("added_min", i64::from(e.minutes).into()), ("budget_min", i64::from(h.budget_min()).into())]);
    let Some(end) = h.deadline_ms() else {
        // its task is not in yet: the budget counts from then, and it reads it there
        return Ok(v);
    };
    let due = super::remind::due(&h, now) == Some(end);
    if due {
        s.record(sid, Event::Reminded { end_ms: end });
    }
    let result = s.result_path(sid);
    let sent = tell_helper(sid, &h, &told(&h, e.minutes, end, now, due.then_some(result.as_path())));
    if let Err(why) = &sent {
        marspot::lx_warn!("helpers.extend_untold", &format!("sid={sid}: {why}"));
    }
    v.set("ends_at", clock(end).into());
    v.set("left_s", ((end.saturating_sub(now) / 1000) as i64).into());
    v.set("told", sent.is_ok().into());
    Ok(v)
}
