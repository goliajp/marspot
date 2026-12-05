//! Getting one binary out of a verified release tarball.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::pending_binary_path;
use crate::clean_spawn::CleanSpawn;

/// `bin` out of `archive`, executable, at `pending/<bin>.part`; None
/// when the archive has none.
pub(super) fn unpack(archive: &Path, bin: &str) -> Result<Option<PathBuf>, String> {
    use std::os::unix::fs::PermissionsExt;
    let part = pending_binary_path(bin).with_extension("part");
    if let Some(parent) = part.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir pending: {}", e))?;
    }
    if !extract_binary(archive, bin, &part)? {
        eprintln!("[updater] tarball had no {bin} — skipping");
        return Ok(None);
    }
    std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("chmod pending {}: {}", bin, e))?;
    strip_quarantine_xattrs(&part);
    Ok(Some(part))
}

/// Strip macOS Gatekeeper / quarantine extended attributes from a
/// freshly-staged binary.  Without this, the first launch of a
/// binary that didn't come from the App Store or a notarised DMG
/// stalls in `_dyld_start` for ~30-60 s while LaunchServices
/// runs a synchronous provenance check — fatal for a "silent"
/// upgrade because the new core / shell appears hung.
pub(super) fn strip_quarantine_xattrs(path: &Path) {
    for attr in &["com.apple.quarantine", "com.apple.provenance"] {
        let _ = Command::new("/usr/bin/xattr")
            .args(["-d", attr])
            .arg(path)
            .clean_output();
    }
}

/// Extract a named binary out of the downloaded tarball into `dst`.
/// We don't care where in the archive it lives — `find_named_file`
/// recurses.  False when the archive holds none.
pub(super) fn extract_binary(archive: &Path, bin_name: &str, dst: &Path) -> Result<bool, String> {
    // Extract to a sibling dir.
    let extract_dir = archive.with_extension("d");
    let _ = std::fs::remove_dir_all(&extract_dir);
    std::fs::create_dir_all(&extract_dir).map_err(|e| format!("mkdir extract: {}", e))?;
    let out = Command::new("/usr/bin/tar")
        .args(["-xzf"])
        .arg(archive)
        .arg("-C")
        .arg(&extract_dir)
        .clean_output()
        .map_err(|e| format!("spawn tar: {}", e))?;
    if !out.status.success() {
        return Err(format!(
            "tar failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let bin = find_named_file(&extract_dir, bin_name);
    if let Some(bin) = &bin {
        std::fs::rename(bin, dst)
            .or_else(|_| std::fs::copy(bin, dst).map(|_| ()))
            .map_err(|e| format!("stage extracted binary: {}", e))?;
    }
    let _ = std::fs::remove_dir_all(&extract_dir);
    Ok(bin.is_some())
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
