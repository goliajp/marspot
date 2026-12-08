//! Silent-update background poller.
//!
//! Once per launch + every `POLL_INTERVAL` afterward, polls the
//! GitHub Releases API for the project's latest tag.  If newer than
//! both the running product version and the installed shell's
//! (`installed_version`), downloads the matching asset plus its
//! detached `.sig`, verifies the signature against the public key
//! compiled into this binary, and stages each binary into the
//! supervisor's pending slot under
//! `~/Library/Caches/marspot/binaries/pending/`.
//!
//! `marspot-shell` is the supervisor — it reads that slot, atomic-swaps
//! `current ← pending`, kills the running core, exec's the new one,
//! and watches probation.  See `bin/marspot-shell/supervisor.rs` for
//! the swap state machine.  The updater here only owns the
//! "download + verify + stage" half.
//!
//! Self-build constraints: HTTP via `/usr/bin/curl`, JSON parsed with
//! a minimal hand-written scanner (only two fields from a known
//! endpoint), signatures verified via `/usr/bin/openssl dgst`.  No
//! new Rust crates; we depend on system tools that ship with every
//! macOS since well before our minimum target.
//!
//! Trust model (v1.1): a release tarball must carry a detached
//! signature made with `keys/marspot-update.sec` (offline / GH
//! secret); the public half is checked in at
//! `keys/marspot-update.pub` and embedded here at compile time, so
//! a compromised GitHub account or CDN can't push runnable binaries.
//! The algorithm is ECDSA P-256 over SHA-256 rather than the
//! Ed25519 originally sketched: macOS's stock `/usr/bin/openssl` is
//! LibreSSL 3.3, which has no Ed25519 in `genpkey`/`pkeyutl` —
//! P-256 + `dgst` is the strongest scheme every supported macOS can
//! verify with system tools alone.  Releases missing a `.sig` asset
//! are rejected outright.

use std::path::{Path, PathBuf};
use marspot_chan::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

mod feed;
mod fetch;
mod place;
mod refused;
mod unpack;
mod verify;
#[cfg(test)]
mod left_out_tests;
#[cfg(test)]
mod stage_tests;

use unpack::unpack;
use feed::{is_newer_than, scrape_asset_url, scrape_string};
use fetch::{download_to, http_get};
use place::{left_out, place_new};
pub use place::{promote_pending_mail, promote_pending_peer, promote_pending_remote, promote_pending_session};
#[cfg(test)]
use place::promote_pending_in;
use verify::verify_signature;

/// How long to wait between background polls of the releases API after
/// the initial startup check.  5 min: a self-used terminal wants fresh
/// builds to land promptly, and one unauthenticated GitHub API call every
/// 5 min is 12/hour — far under the 60/hour anonymous limit — with
/// negligible CPU (a sleeping thread that wakes briefly).
const POLL_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// Default GitHub Releases endpoint.  Overridable via
/// `MARSPOT_UPDATE_FEED` for dev / staging — the env var should
/// point at a URL with the same JSON shape.
const DEFAULT_FEED: &str = "https://api.github.com/repos/goliajp/marspot/releases/latest";

/// The running background updater.  Dropping it ends the polling: the
/// thread is gone before its next look.
pub struct Poller {
    _stop: Sender<()>,
}

/// Spawn the background updater.  `arrived` is called on its thread when
/// binaries an update had left out (`place::left_out`) came into place.
pub fn spawn(version: String, arrived: impl Fn() + Send + 'static) -> Poller {
    let (stop, stopped) = channel();
    crate::threads::Builder::new()
        .name("marspot-updater".into())
        .spawn(move || {
            // Stagger a touch so we don't race the GUI's first paint on
            // startup; 30s is enough for shell prompts to land first.
            // What the update left out is waited for, so that is looked for
            // at once.
            let first = if left_out(&cache_dir()).is_empty() { 30 } else { 1 };
            poll(&stopped, Duration::from_secs(first), POLL_INTERVAL, || {
                let missing = left_out(&cache_dir()).len();
                if let Err(e) = check_and_stage(&version) {
                    eprintln!("[updater] check failed: {}", e);
                }
                if left_out(&cache_dir()).len() < missing {
                    arrived();
                }
            })
        })
        .expect("spawn updater thread");
    Poller { _stop: stop }
}

/// Run `check` after `first` and then once every `period`, until the
/// sender of `stopped` is dropped.
fn poll(stopped: &Receiver<()>, first: Duration, period: Duration, mut check: impl FnMut()) {
    let mut wait = first;
    while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(wait) {
        check();
        wait = period;
    }
}

#[cfg(test)]
fn pending_already_staged() -> bool {
    // Any one of the binaries having a pending entry counts —
    // the shell will pick them up next focus-loss / SIGUSR1.
    STAGED_BINARIES
        .iter()
        .any(|b| pending_binary_path(b).exists())
}

fn cache_dir() -> PathBuf {
    crate::paths::state_root()
}

fn pending_binary_path(bin_name: &str) -> PathBuf {
    // Step 5+ / Task A: lives under `binaries/pending/<bin_name>` so
    // the supervisor (marspot-shell) finds it via `BinaryTree::pending()`.
    cache_dir().join("binaries/pending").join(bin_name)
}

/// The binaries the release tarball is expected to ship, staged in
/// this order: a shell may swap images the moment its own pending slot
/// fills, so everything it takes from `pending/` at its next start
/// (marspot-mail, the message process; marspot-remote, the remote
/// clients'; marspot-peer, the command the agents' hooks and MCP
/// servers run) and every layer below it is staged first, the shell last.  marspot-session swaps per pane with
/// replay, core next (no session loss), shell last (window flash).  A
/// tarball missing any of these still stages the rest:
/// `extract_binary` is a named lookup that soft-skips absentees, so
/// legacy single-binary releases keep working.
const STAGED_BINARIES: &[&str] =
    &["marspot-session", "marspot-core", "marspot-mail", "marspot-remote", "marspot-peer", "marspot-shell"];

/// The version to judge a release against: the newer of the running
/// image's and the installed shell's.  The running image can be far
/// behind what `current/` holds (a cold start runs the app bundle's
/// shell), and judged against it an old release looks new.
fn installed_version(running: &str) -> String {
    let shell = cache_dir().join("binaries/current/marspot-shell");
    let installed = std::fs::read(shell).ok().and_then(|buf| {
        crate::stage_age::marker(&buf, b"MARSPOT_PRODUCT=", |s| {
            !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        })
        .map(str::to_string)
    });
    match installed {
        Some(v) if is_newer_than(&v, running) => v,
        _ => running.to_string(),
    }
}

fn feed_url() -> String {
    std::env::var("MARSPOT_UPDATE_FEED").unwrap_or_else(|_| DEFAULT_FEED.into())
}

/// Top-level orchestration: fetch the feed, decide whether it points
/// to a version newer than the running one, download / verify /
/// stage if so.  The running version's own release is fetched only for
/// what the update to it left out, which goes straight into `current/`.
/// Returns `true` when a binary was staged or placed this iteration.
fn check_and_stage(running_version: &str) -> Result<bool, String> {
    let json = http_get(&feed_url(), 8 * 1024 * 1024)?;
    let body = std::str::from_utf8(&json).map_err(|e| format!("non-utf8 feed: {}", e))?;
    let tag =
        scrape_string(body, "\"tag_name\"").ok_or_else(|| "feed missing tag_name".to_string())?;
    let normalized = tag.trim_start_matches('v').to_string();
    let newer = is_newer_than(&normalized, &installed_version(running_version));
    let bins = match () {
        _ if refused::contains(&normalized) => Vec::new(),
        _ if newer => STAGED_BINARIES.to_vec(),
        _ if normalized == running_version => left_out(&cache_dir()),
        _ => Vec::new(),
    };
    if bins.is_empty() {
        return Ok(false);
    }
    let asset_name = asset_filename();
    let asset_url = scrape_asset_url(body, &asset_name)
        .ok_or_else(|| format!("feed has no asset named {} for tag {}", asset_name, tag))?;
    let sig_name = format!("{}.sig", asset_name);
    let sig_url = scrape_asset_url(body, &sig_name).ok_or_else(|| {
        format!(
            "feed has no signature asset {} for tag {} — unsigned releases are rejected",
            sig_name, tag
        )
    })?;

    // Download to temp files, then verify, then stage.  If verify
    // fails the staged path never gets written, so the supervisor
    // never sees a bad binary.
    let tmp = cache_dir().join("download/marspot.tar.gz");
    let tmp_sig = cache_dir().join("download/marspot.tar.gz.sig");
    if let Some(parent) = tmp.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir tmp: {}", e))?;
    }
    download_to(&asset_url, &tmp)?;
    download_to(&sig_url, &tmp_sig)?;
    if let Err(e) = verify_signature(&tmp, &tmp_sig) {
        let _ = std::fs::remove_file(&tmp);
        let _ = std::fs::remove_file(&tmp_sig);
        return Err(format!("signature verification failed: {}", e));
    }
    let _ = std::fs::remove_file(&tmp_sig);
    // Each binary into its own pending slot, or straight into place.
    // The lookup is by name, so a tarball with only `marspot-core`
    // (legacy single-binary releases) still works.
    let (mut extracted_any, mut staged_any) = (false, false);
    let taken = bins.iter().try_for_each(|bin| {
        let took = if newer { stage_from(&tmp, bin, &tag)? } else { place_from(&tmp, bin)? };
        extracted_any |= took.is_some();
        staged_any |= took == Some(true);
        Ok::<(), String>(())
    });
    let _ = std::fs::remove_file(&tmp);
    taken?;
    if !extracted_any {
        if !newer {
            refused::remember(&normalized);
        }
        return Err("tarball contained none of the expected binaries".to_string());
    }
    if staged_any && !newer {
        crate::lx_event!("UPDATE_LEFT_OUT_PLACED", "binaries the update could not bring came from this version's release", tag = tag.as_str(), bins = bins.join(" "));
    } else if staged_any {
        crate::lx_event!("UPDATE_STAGED", "a release was downloaded, verified and staged", tag = tag.as_str());
    } else {
        refused::remember(&normalized);
    }
    Ok(staged_any)
}

/// Unpack `bin` from the verified `archive` into `pending/`, marked as
/// the updater's stage before it lands there.  `None` when the archive
/// has no such binary, otherwise whether it stayed staged (an older
/// build than `current/` is refused).
fn stage_from(archive: &Path, bin: &str, tag: &str) -> Result<Option<bool>, String> {
    let pending = pending_binary_path(bin);
    let Some(part) = unpack(archive, bin)? else { return Ok(None) };
    crate::stage_age::mark_updater_stage(&pending, tag).map_err(|e| format!("mark pending {}: {}", bin, e))?;
    std::fs::rename(&part, &pending).map_err(|e| format!("stage pending {}: {}", bin, e))?;
    let current = cache_dir().join("binaries/current").join(bin);
    Ok(Some(!crate::stage_age::refuse_older_pending(&pending, &current, bin)))
}

/// Unpack `bin` into `current/`, never through its pending slot, which
/// a starting image or message process empties.  `None` as in
/// [`stage_from`], otherwise whether it was placed.
fn place_from(archive: &Path, bin: &str) -> Result<Option<bool>, String> {
    let Some(part) = unpack(archive, bin)? else { return Ok(None) };
    place_new(&part, &cache_dir().join("binaries/current").join(bin)).map(Some)
}

fn asset_filename() -> String {
    // Architecture-tagged so a GitHub Release with both arm64 + x86
    // tarballs hands us the right one.  Only aarch64 is supported
    // today, but the format anticipates a multi-arch release manifest.
    "marspot-aarch64-apple-darwin.tar.gz".to_string()
}

#[cfg(test)]
mod tests {
    use super::verify::{UPDATE_PUBKEY_PEM, verify_signature_with};
    use super::*;
    use std::process::Command;

    #[test]
    fn scrape_simple_string_field() {
        let body = r#"{"tag_name": "v1.2.3", "other": "x"}"#;
        assert_eq!(scrape_string(body, "\"tag_name\""), Some("v1.2.3".into()));
    }

    #[test]
    fn scrape_string_handles_escapes() {
        let body = r#"{"name": "with \"quotes\" inside"}"#;
        assert_eq!(
            scrape_string(body, "\"name\""),
            Some("with \"quotes\" inside".into())
        );
    }

    #[test]
    fn promote_pending_session_moves_into_current_and_is_idempotent() {
        let dir = std::env::temp_dir().join(format!("marspot-promote-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pend = dir.join("binaries/pending");
        std::fs::create_dir_all(&pend).unwrap();
        std::fs::write(pend.join("marspot-session"), b"NEW-ENGINE").unwrap();

        // First call promotes pending → current.
        assert!(promote_pending_in(&dir, "marspot-session").unwrap());
        assert!(!dir.join("binaries/pending/marspot-session").exists());
        assert_eq!(
            std::fs::read(dir.join("binaries/current/marspot-session")).unwrap(),
            b"NEW-ENGINE"
        );
        // Second call is a no-op (nothing staged) — never clobbers current.
        assert!(!promote_pending_in(&dir, "marspot-session").unwrap());
        assert_eq!(
            std::fs::read(dir.join("binaries/current/marspot-session")).unwrap(),
            b"NEW-ENGINE"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A shell that swaps as soon as its own slot fills must find the
    /// message process it starts next already staged.
    #[test]
    fn the_shell_is_staged_last() {
        assert_eq!(STAGED_BINARIES.last(), Some(&"marspot-shell"));
        assert!(STAGED_BINARIES.contains(&"marspot-mail"));
        assert!(STAGED_BINARIES.contains(&"marspot-peer"));
    }

    #[test]
    fn version_ordering() {
        // The pair that kept the channel dead: the shell passed the
        // core layer's build number as "what I am running", and the
        // feed offers a release tag.  0.4.0 is not newer than 0.12.219
        // and never would be, whatever we released.
        assert!(!is_newer_than("0.4.0", "0.12.219"));
        // What it compares now: a product version against the next one.
        assert!(is_newer_than("0.4.1", "0.4.0"));
        assert!(is_newer_than("0.2.1", "0.2.0"));
        assert!(is_newer_than("1.0.0", "0.99.99"));
        assert!(!is_newer_than("0.2.0", "0.2.0"));
        assert!(!is_newer_than("0.1.9", "0.2.0"));
        assert!(is_newer_than("0.3.0", "0.3.0-rc1"));
    }

    #[test]
    fn embedded_pubkey_is_pem() {
        assert!(UPDATE_PUBKEY_PEM.starts_with("-----BEGIN PUBLIC KEY-----"));
        assert!(
            UPDATE_PUBKEY_PEM
                .trim_end()
                .ends_with("-----END PUBLIC KEY-----")
        );
    }

    /// Round-trip against a throwaway P-256 keypair: a good
    /// signature verifies, a tampered file does not.  Exercises the
    /// exact openssl invocation production uses.
    #[test]
    fn signature_verify_roundtrip() {
        let dir = std::env::temp_dir().join(format!("marspot-sigtest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sec = dir.join("test.sec");
        let pubk = dir.join("test.pub");
        let file = dir.join("payload.bin");
        let sig = dir.join("payload.bin.sig");

        let genkey = Command::new("/usr/bin/openssl")
            .args([
                "ecparam",
                "-genkey",
                "-name",
                "prime256v1",
                "-noout",
                "-out",
            ])
            .arg(&sec)
            .output()
            .unwrap();
        assert!(genkey.status.success(), "genkey failed");
        let pubout = Command::new("/usr/bin/openssl")
            .arg("ec")
            .arg("-in")
            .arg(&sec)
            .arg("-pubout")
            .arg("-out")
            .arg(&pubk)
            .output()
            .unwrap();
        assert!(pubout.status.success(), "pubout failed");

        std::fs::write(&file, b"release payload bytes").unwrap();
        let sign = Command::new("/usr/bin/openssl")
            .arg("dgst")
            .arg("-sha256")
            .arg("-sign")
            .arg(&sec)
            .arg("-out")
            .arg(&sig)
            .arg(&file)
            .output()
            .unwrap();
        assert!(sign.status.success(), "sign failed");

        assert!(verify_signature_with(&pubk, &file, &sig).is_ok());

        // Tamper → must fail.
        std::fs::write(&file, b"release payload bytes, but evil").unwrap();
        assert!(verify_signature_with(&pubk, &file, &sig).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod poll_tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// The checks come on the clock until the poller is dropped, and the
    /// thread is gone after that: it is joined here, which a thread
    /// still asleep on its period would never let happen.
    #[test]
    fn the_polling_ends_when_the_poller_is_dropped() {
        let (stop, stopped) = channel();
        let checks = Arc::new(AtomicU32::new(0));
        let counted = Arc::clone(&checks);
        let t = crate::threads::spawn(move || {
            poll(&stopped, Duration::ZERO, Duration::from_secs(3600), || {
                counted.fetch_add(1, Ordering::SeqCst);
            });
        });
        while checks.load(Ordering::SeqCst) == 0 {
            std::thread::yield_now();
        }
        drop(stop);
        t.join().expect("the thread ends");
        assert_eq!(checks.load(Ordering::SeqCst), 1, "a check ran after the stop");
    }
}
