//! The updater's two HTTP calls, through the system curl.

use std::path::Path;
use std::process::Command;
use crate::clean_spawn::CleanSpawn;

/// `curl -sSf -L --max-filesize <cap> <url>`.  Returns the body
/// bytes.  Stdout is collected; non-zero exit code becomes an Err.
pub(super) fn http_get(url: &str, cap: usize) -> Result<Vec<u8>, String> {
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
        .clean_output()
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

pub(super) fn download_to(url: &str, dst: &Path) -> Result<(), String> {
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
        .clean_output()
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
