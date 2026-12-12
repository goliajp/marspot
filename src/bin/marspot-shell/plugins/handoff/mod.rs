//! Handing a pane's conversation between claude, codex, gemini and kimi (RFC-009).

mod carried;
mod claude;
mod codex;
mod codex_stop;
pub(crate) use codex_stop::running_turn;
mod gemini;
pub(crate) mod handed;
mod kimi;
pub(crate) mod launch_flags;
pub(crate) mod launch_line;
pub(crate) mod history;
pub(crate) use marspot_peer::json;
mod ledger;
mod menu;
mod note;
mod resume;
mod switch;
mod tags;
mod transcript;

pub use carried::remember_gemini_model;
pub(crate) use resume::{after_failed_switch, after_quota_warning, resume_word};
pub use menu::{menu_rows, named, own_rows, profiles, profiles_in, signed_in, signed_in_with};
pub use switch::{kimi_resume, kimi_resume_ledger, switch_op, Leaving};
pub(crate) use ledger::write_atomic;
pub use tags::{parse_tag, profile_tag, Pick};
pub use transcript::Agent;
