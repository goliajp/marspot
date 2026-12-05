//! marspot-term — the zero-GUI terminal engine.
//!
//! Everything marspot needs to drive a terminal session that does NOT
//! touch the window system: the VT/xterm parser, the cell grid + bounded
//! scrollback, the terminal emulator, the PTY, the shelld client +
//! protocol, the shell↔core wire protocol, layout geometry, the update
//! poller, render-input data types, and the pure key→bytes mapping.
//!
//! Deliberately depends on nothing that links AppKit/Metal/CoreText, so
//! a light per-session process (target #4's L3) links it at a ~3–5 MB
//! resident floor.  The GUI crate (`marspot`) re-exports this whole
//! surface (`pub use marspot_term::*`) so existing `marspot::grid::...`
//! paths keep resolving.

pub mod agent;
#[cfg(any(test, feature = "alloc-count"))]
pub mod alloc_count;
pub mod async_writer;
pub mod base64;
pub mod binary_tree;
pub mod build;
pub mod bytelog;
pub mod emoji_presentation;
pub mod fast_hash;
pub mod id_hash;
pub mod threads;
pub mod to_drive;
pub mod frame_writer;
#[cfg(target_os = "macos")]
pub mod fs_watch;
#[cfg(target_os = "macos")]
pub mod launch;
pub mod grapheme;
pub mod grid;
pub mod grid_links;
pub mod osc8;
pub mod idle_pages;
pub mod logx;
pub mod mailbox;
pub mod loop_watch;
pub mod scrollback_search;
pub(crate) mod segment;
pub mod signals;
pub mod stage_age;
pub mod unicode_data;
pub mod uds_path;

/// Fingerprint embedded into the binary's rodata so `install-local.sh`
/// can extract the git sha + build timestamp via `strings BIN | grep
/// MARSPOT_FP=` without running the binary. `#[used]` keeps the linker
/// from stripping it. Mirrors the equivalent constant in the root
/// `marspot` crate (`src/lib.rs::MARSPOT_FP`) so binaries that link
/// only marspot-term (notably `marspot-session`) also carry it.
#[used]
#[unsafe(no_mangle)]
pub static MARSPOT_FP_TERM: &str = concat!(
    "MARSPOT_FP=",
    env!("MARSPOT_GIT_SHA"),
    "|",
    env!("MARSPOT_BUILD_TS"),
    "|END"
);

/// Per-layer version vector — mirrors `MARSPOT_LAYER_VERS` in the
/// root `marspot` crate so binaries that link only marspot-term
/// (notably `marspot-session`) carry the same marker.  See the
/// root crate for the rationale: `install-local.sh` reads this
/// from each binary, compares against the running binary's
/// per-layer version, and skips stage + SIGUSR1 when the layer's
/// version is unchanged — so a pure-L2 change doesn't trigger the
/// L1 self-execv flash.
#[used]
#[unsafe(no_mangle)]
pub static MARSPOT_LAYER_VERS_TERM: &str = concat!(
    "MARSPOT_LAYER_VERS=shell:",
    env!("MARSPOT_VERSION_SHELL"),
    "|core:",
    env!("MARSPOT_VERSION_CORE"),
    "|session:",
    env!("MARSPOT_VERSION_SESSION"),
    "|END"
);
pub mod grid_shm;
pub mod input_core;
pub mod key_text;
pub mod language;
pub mod kept_panes;
pub mod layout;
pub mod parser;
pub mod owner;
pub mod palette;
pub mod paste;
pub mod pane_code;
pub mod pane_names;
pub mod paths;
pub mod host_load;
pub mod exec_contract;
pub mod inherited_fds;
pub mod clean_spawn;
pub mod exec_lock;
#[cfg(any(test, feature = "test-hooks"))]
pub mod fd_window;
pub mod platform;
pub mod submit_receipt;
pub mod system_language;
pub mod system_theme;
pub mod pty;
pub mod render;
pub mod scrollback;
pub mod session;
pub mod tabs;
#[doc(hidden)]
pub mod test_env;
pub mod session_registry;
pub mod session_state;
pub mod settings;
pub mod shell_proto;
pub mod terminal;
pub mod uds_session_client;
pub mod updater;
pub mod wire_files;
