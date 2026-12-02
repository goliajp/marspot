//! The two things the updater reads out of the releases feed, and how
//! it orders version tags.

/// Tiny "parse what I need" scraper.  Given a substring of the
/// shape `"tag_name": "value"`, returns `value`.  Sufficient for the
/// two top-level fields we care about (tag_name, name).  Tolerant of
/// whitespace; respects backslash escapes only enough to detect end
/// of string.
pub(super) fn scrape_string(body: &str, key: &str) -> Option<String> {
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
pub(super) fn scrape_asset_url(body: &str, asset_name: &str) -> Option<String> {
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
pub(super) fn is_newer_than(candidate: &str, current: &str) -> bool {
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

