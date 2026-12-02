//! Silent-update background poller.
//!
//! Once per launch + every `POLL_INTERVAL` afterward, polls the
//! GitHub Releases API for the project's latest tag.  If newer than
//! `CARGO_PKG_VERSION`, downloads the matching asset plus its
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
use std::process::Command;
use marspot_chan::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

mod verify;
#[cfg(test)]
mod stage_tests;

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

/// Spawn the background updater.
pub fn spawn(version: String) -> Poller {
    let (stop, stopped) = channel();
    crate::threads::Builder::new()
        .name("marspot-updater".into())
        .spawn(move || {
            // Stagger a touch so we don't race the GUI's first paint on
            // startup; 30s is enough for shell prompts to land first.
            poll(&stopped, Duration::from_secs(30), POLL_INTERVAL, || {
                if let Err(e) = check_and_stage(&version) {
                    eprintln!("[updater] check failed: {}", e);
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
    // Any one of the three binaries having a pending entry counts —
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
/// (marspot-mail, the message process) and every layer below it is
/// staged first, the shell last.  marspot-session swaps per pane with
/// replay, core next (no session loss), shell last (window flash).  A
/// tarball missing any of these still stages the rest:
/// `extract_binary` is a named lookup that soft-skips absentees, so
/// legacy single-binary releases keep working.
const STAGED_BINARIES: &[&str] = &["marspot-session", "marspot-core", "marspot-mail", "marspot-shell"];

fn feed_url() -> String {
    std::env::var("MARSPOT_UPDATE_FEED").unwrap_or_else(|_| DEFAULT_FEED.into())
}

/// Top-level orchestration: fetch the feed, decide whether it points
/// to a version newer than the running one, download / verify /
/// stage if so.  Returns `true` when a binary was staged this
/// iteration.
fn check_and_stage(running_version: &str) -> Result<bool, String> {
    let json = http_get(&feed_url(), 8 * 1024 * 1024)?;
    let body = std::str::from_utf8(&json).map_err(|e| format!("non-utf8 feed: {}", e))?;
    let tag =
        scrape_string(body, "\"tag_name\"").ok_or_else(|| "feed missing tag_name".to_string())?;
    let normalized = tag.trim_start_matches('v').to_string();
    if !is_newer_than(&normalized, running_version) {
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
    // Extract each layer's binary out of the tarball into its own
    // pending slot.  `extract_binary` is named-lookup, so a tarball
    // with only `marspot-core` (legacy single-binary releases) still
    // works — the shell/shelld extracts will silently no-op when the
    // binary isn't in the archive.
    let mut staged_any = false;
    for bin in STAGED_BINARIES {
        let pending = pending_binary_path(bin);
        if let Some(parent) = pending.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("mkdir pending: {}", e))?;
        }
        match extract_binary(&tmp, bin, &pending) {
            Ok(()) => {
                use std::os::unix::fs::PermissionsExt;
                let mut perms = std::fs::metadata(&pending)
                    .map_err(|e| format!("stat pending {}: {}", bin, e))?
                    .permissions();
                perms.set_mode(0o755);
                std::fs::set_permissions(&pending, perms)
                    .map_err(|e| format!("chmod pending {}: {}", bin, e))?;
                strip_quarantine_xattrs(&pending);
                staged_any = true;
            }
            Err(e) => {
                eprintln!("[updater] tarball had no {bin}: {e} — skipping");
            }
        }
    }
    let _ = std::fs::remove_file(&tmp);
    if !staged_any {
        return Err("tarball contained none of the expected binaries".to_string());
    }
    Ok(true)
}

/// Strip macOS Gatekeeper / quarantine extended attributes from a
/// freshly-staged binary.  Without this, the first launch of a
/// binary that didn't come from the App Store or a notarised DMG
/// stalls in `_dyld_start` for ~30-60 s while LaunchServices
/// runs a synchronous provenance check — fatal for a "silent"
/// upgrade because the new core / shell appears hung.
fn strip_quarantine_xattrs(path: &Path) {
    for attr in &["com.apple.quarantine", "com.apple.provenance"] {
        let _ = Command::new("/usr/bin/xattr")
            .args(["-d", attr])
            .arg(path)
            .output();
    }
}

/// Consume a staged `pending/marspot-session` by promoting it into
/// `current/`.  marspot-core (the only spawner of session engines)
/// calls this at boot and on a session-only live swap (SIGUSR2), so the
/// session binary tracks core in lockstep without the supervisor having
/// to know about it.  No probation: the per-pane swap is self-guarding
/// (`L3Conn::try_promote` adopts the replacement only once it has
/// replayed and published a frame, so a session binary that can't boot
/// leaves the old child serving), and the binary was signature-verified
/// before it ever reached `pending/`.  Returns `Ok(true)` when a
/// promotion happened, `Ok(false)` when nothing was staged.
pub fn promote_pending_session() -> std::io::Result<bool> {
    promote_pending_in(&cache_dir(), "marspot-session")
}

/// The same for `pending/marspot-mail`, which the shell takes before it
/// starts a message process.
pub fn promote_pending_mail() -> std::io::Result<bool> {
    promote_pending_in(&cache_dir(), "marspot-mail")
}

fn promote_pending_in(root: &Path, bin: &str) -> std::io::Result<bool> {
    let pending = root.join("binaries/pending").join(bin);
    if !pending.exists() {
        return Ok(false);
    }
    let current = root.join("binaries/current").join(bin);
    if let Some(parent) = current.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(&pending, &current)?;
    strip_quarantine_xattrs(&current);
    Ok(true)
}

fn asset_filename() -> String {
    // Architecture-tagged so a GitHub Release with both arm64 + x86
    // tarballs hands us the right one.  Only aarch64 is supported
    // today, but the format anticipates a multi-arch release manifest.
    "marspot-aarch64-apple-darwin.tar.gz".to_string()
}

/// Tiny "parse what I need" scraper.  Given a substring of the
/// shape `"tag_name": "value"`, returns `value`.  Sufficient for the
/// two top-level fields we care about (tag_name, name).  Tolerant of
/// whitespace; respects backslash escapes only enough to detect end
/// of string.
fn scrape_string(body: &str, key: &str) -> Option<String> {
    let i = body.find(key)?;
    let after = &body[i + key.len()..];
    let colon = after.find(':')?;
    let after = &after[colon + 1..];
    // Skip whitespace
    let after = after.trim_start();
    if !after.starts_with('"') {
        return None;
    }
    let after = &after[1..];
    let mut out = String::new();
    let mut chars = after.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                match next {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
            }
            continue;
        }
        if c == '"' {
            return Some(out);
        }
        out.push(c);
    }
    None
}

/// Locate the asset block matching `asset_name`, then pull its
/// `browser_download_url`.  We scan for `"name": "<asset_name>"`
/// and walk forward from there.
fn scrape_asset_url(body: &str, asset_name: &str) -> Option<String> {
    let needle = format!("\"name\":\"{}\"", asset_name);
    let i = body.replace(' ', "").find(&needle).map(|i| (i, true));
    let pos = i.or_else(|| {
        // Fallback: search with one space variant
        let needle = format!("\"name\": \"{}\"", asset_name);
        body.find(&needle).map(|i| (i, false))
    })?;
    let (start, was_compact) = pos;
    let slice = if was_compact {
        // Re-find in original body to map back accurately.  This
        // path is rare; GitHub returns spaces.
        let i = body.find(asset_name)?;
        &body[i..]
    } else {
        &body[start..]
    };
    scrape_string(slice, "\"browser_download_url\"")
}

/// Compare semver-shaped strings.  Returns true when `candidate`
/// strictly orders later than `current`.  Strict enough for the
/// `MAJOR.MINOR.PATCH` strings cargo produces; tolerant of an
/// optional `-suffix` for pre-release tags.
fn is_newer_than(candidate: &str, current: &str) -> bool {
    fn split(s: &str) -> (Vec<u64>, bool) {
        let (core, has_pre) = match s.find('-') {
            Some(i) => (&s[..i], true),
            None => (s, false),
        };
        let parts = core
            .split('.')
            .map(|p| p.parse::<u64>().unwrap_or(0))
            .collect();
        (parts, has_pre)
    }
    let (c_parts, c_pre) = split(candidate);
    let (r_parts, r_pre) = split(current);
    let n = c_parts.len().max(r_parts.len());
    for i in 0..n {
        let a = c_parts.get(i).copied().unwrap_or(0);
        let b = r_parts.get(i).copied().unwrap_or(0);
        if a > b {
            return true;
        }
        if a < b {
            return false;
        }
    }
    // Numeric parts equal; semver precedence puts a pre-release tag
    // below its base release (so 0.3.0 > 0.3.0-rc1).
    !c_pre && r_pre
}

/// `curl -sSf -L --max-filesize <cap> <url>`.  Returns the body
/// bytes.  Stdout is collected; non-zero exit code becomes an Err.
fn http_get(url: &str, cap: usize) -> Result<Vec<u8>, String> {
    let out = Command::new("/usr/bin/curl")
        .args([
            "-sSfL",
            "--max-time",
            "30",
            "--max-filesize",
            &cap.to_string(),
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "User-Agent: marspot-updater",
            url,
        ])
        .output()
        .map_err(|e| format!("spawn curl: {}", e))?;
    if !out.status.success() {
        return Err(format!(
            "curl {} exited {}: {}",
            url,
            out.status,
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(out.stdout)
}

fn download_to(url: &str, dst: &Path) -> Result<(), String> {
    let out = Command::new("/usr/bin/curl")
        .args([
            "-sSfL",
            "--max-time",
            "120",
            "--max-filesize",
            "104857600", // 100 MiB hard cap on downloads
            "-H",
            "User-Agent: marspot-updater",
            "-o",
        ])
        .arg(dst)
        .arg(url)
        .output()
        .map_err(|e| format!("spawn curl download: {}", e))?;
    if !out.status.success() {
        return Err(format!(
            "curl download {} exited {}: {}",
            url,
            out.status,
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(())
}

/// Extract a named binary out of the downloaded tarball into `dst`.
/// We don't care where in the archive it lives — `find_named_file`
/// recurses.  A v1-style tarball (only `marspot-core`) returns an
/// error for the shell + shelld lookups; callers treat that as a
/// soft skip.
fn extract_binary(archive: &Path, bin_name: &str, dst: &Path) -> Result<(), String> {
    // Extract to a sibling dir.
    let extract_dir = archive.with_extension("d");
    let _ = std::fs::remove_dir_all(&extract_dir);
    std::fs::create_dir_all(&extract_dir).map_err(|e| format!("mkdir extract: {}", e))?;
    let out = Command::new("/usr/bin/tar")
        .args(["-xzf"])
        .arg(archive)
        .arg("-C")
        .arg(&extract_dir)
        .output()
        .map_err(|e| format!("spawn tar: {}", e))?;
    if !out.status.success() {
        return Err(format!(
            "tar failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let bin = find_named_file(&extract_dir, bin_name)
        .ok_or_else(|| format!("extracted tar contained no '{}' binary", bin_name))?;
    std::fs::rename(&bin, dst)
        .or_else(|_| std::fs::copy(&bin, dst).map(|_| ()))
        .map_err(|e| format!("stage extracted binary: {}", e))?;
    let _ = std::fs::remove_dir_all(&extract_dir);
    Ok(())
}

fn find_named_file(dir: &Path, name: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() && path.file_name().and_then(|s| s.to_str()) == Some(name) {
            return Some(path);
        }
        if path.is_dir()
            && let Some(p) = find_named_file(&path, name)
        {
            return Some(p);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::verify::{UPDATE_PUBKEY_PEM, verify_signature_with};
    use super::*;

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
