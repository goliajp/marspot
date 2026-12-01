//! What a person is told about an agent login that needs them, in each
//! language: on an account card (`who` empty) and in a notice, which
//! names the account first.

use std::fmt;

use super::arg::LoginNote;

pub(super) fn en(out: &mut dyn fmt::Write, who: &str, note: LoginNote) -> fmt::Result {
    if !who.is_empty() {
        write!(out, "{who}: ")?;
    }
    match note {
        LoginNote::EndsAt(at) => write!(out, "log in again by {at}"),
        LoginNote::Ended => write!(out, "login expired, log in again"),
        LoginNote::Idle(days) => write!(out, "not renewed for {days} days"),
        LoginNote::Out => write!(out, "not logged in"),
        LoginNote::Refused => write!(out, "login refused, log in again"),
    }
}

pub(super) fn ja(out: &mut dyn fmt::Write, who: &str, note: LoginNote) -> fmt::Result {
    if !who.is_empty() {
        write!(out, "{who}：")?;
    }
    match note {
        LoginNote::EndsAt(at) => write!(out, "{at}までに再ログイン"),
        LoginNote::Ended => write!(out, "ログイン期限切れ、再ログインが必要"),
        LoginNote::Idle(days) => write!(out, "{days}日間更新なし"),
        LoginNote::Out => write!(out, "未ログイン"),
        LoginNote::Refused => write!(out, "ログインが拒否された、再ログインが必要"),
    }
}

pub(super) fn zh_hans(out: &mut dyn fmt::Write, who: &str, note: LoginNote) -> fmt::Result {
    if !who.is_empty() {
        write!(out, "{who}：")?;
    }
    match note {
        LoginNote::EndsAt(at) => write!(out, "请在 {at} 前重新登录"),
        LoginNote::Ended => write!(out, "登录已过期，需要重新登录"),
        LoginNote::Idle(days) => write!(out, "已 {days} 天没有续期"),
        LoginNote::Out => write!(out, "未登录"),
        LoginNote::Refused => write!(out, "登录被拒绝，需要重新登录"),
    }
}
