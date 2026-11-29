//! Which gemini release to have when the latest has no build for this
//! machine: the highest published one that does.
//!
//! What was decided is kept per latest tag, so a latest release that
//! stays without a build costs no second request and says so once,
//! not on every pass.

use marspot_peer::json::{self, Value};
use marspot_term::lx_info;

use super::{Release, has_asset, release_from, should_install, usable_tag};

/// The latest tag already dealt with for having no build here: held
/// at an older release, or reported once as a failure.
#[derive(Default)]
pub(crate) struct Held {
    latest: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub(in super::super) struct Pick {
    pub release: Release,
    /// The latest tag, when it had no build and `release` is older.
    pub instead_of: Option<String>,
}

impl Held {
    /// `pick` was just installed; a latest without a build that it
    /// stands in for is not looked into again.
    pub(in super::super) fn installed(&mut self, pick: &Pick) {
        if let Some(latest) = &pick.instead_of {
            self.latest = Some(latest.clone());
        }
    }

    fn keep(&mut self, latest: &str, ours: Option<&str>, newest: &str) {
        lx_info!(
            "agents.install_held",
            "an older gemini release is kept",
            latest = latest,
            kept = ours.unwrap_or_default(),
            newest_with_build = newest,
            why = "no_standalone_asset"
        );
        self.latest = Some(latest.to_string());
    }
}

/// The release to install, if any, given the body of `releases/latest`;
/// `recent` fetches the list of recent releases and is called only
/// when the latest has no `asset` and that latest was not dealt with
/// before.
pub(in super::super) fn decide(
    latest_body: &str,
    recent: impl FnOnce() -> Result<String, String>,
    asset: &str,
    present: bool,
    ours: Option<&str>,
    held: &mut Held,
) -> Result<Option<Pick>, String> {
    let v = json::parse(latest_body).map_err(|e| format!("release: {e}"))?;
    if has_asset(&v, asset) {
        let release = release_from(&v, asset)?;
        // the fallback may have put a release above the latest here
        let above = present && ours.is_some_and(|o| newer(o, &release.tag));
        return Ok((should_install(present, ours, &release.tag) && !above).then_some(Pick { release, instead_of: None }));
    }
    let latest = usable_tag(&v).ok_or("release: no usable tag_name")?;
    // a deleted gemini is installed again whatever was held
    if present && held.latest.as_deref() == Some(latest) {
        return Ok(None);
    }
    let Some(release) = highest_with(&recent()?, asset)? else {
        held.latest = Some(latest.to_string());
        return Err(format!("release {latest} has no {asset}, nor has any recent release"));
    };
    if !present || ours.is_some_and(|o| newer(&release.tag, o)) {
        return Ok(Some(Pick { release, instead_of: Some(latest.to_string()) }));
    }
    held.keep(latest, ours, &release.tag);
    Ok(None)
}

/// Whether `tag` is a strictly higher `vMAJ.MIN.PATCH` than `ours`.
/// The list is not in version order and its content is not ours, so
/// the fallback never goes down, and a tag of any other form replaces
/// nothing.
fn newer(tag: &str, ours: &str) -> bool {
    matches!((semver(tag), semver(ours)), (Some(t), Some(o)) if t > o)
}

fn semver(tag: &str) -> Option<(u64, u64, u64)> {
    let mut parts = tag.strip_prefix('v')?.split('.');
    let mut num = || -> Option<u64> {
        parts.next().filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))?.parse().ok()
    };
    let v = (num()?, num()?, num()?);
    parts.next().is_none().then_some(v)
}

/// The highest published release in a list from GitHub that has
/// `asset`; drafts and prereleases do not count.
fn highest_with(body: &str, asset: &str) -> Result<Option<Release>, String> {
    let v = json::parse(body).map_err(|e| format!("releases: {e}"))?;
    // an error reply (a rate limit) is an object, and must not read as
    // "no release has it"
    let Value::Arr(list) = &v else {
        return Err("releases: not a list".into());
    };
    let flag = |r: &Value, k: &str| r.get(k).and_then(Value::bool) == Some(true);
    let with: Vec<&Value> = list.iter().filter(|r| !flag(r, "draft") && !flag(r, "prerelease") && has_asset(r, asset)).collect();
    // the list is in publishing order, and a patch to an older line may
    // come after a newer release: the highest version wins, the first
    // listed only when none reads as one
    let highest = with.iter().filter_map(|r| r.str_at("tag_name").and_then(semver).map(|v| (v, *r))).max_by_key(|(v, _)| *v).map(|(_, r)| r);
    highest.or(with.first().copied()).map(|r| release_from(r, asset)).transpose()
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    const ARM: &str = "gemini-darwin-arm64-unsigned.zip";
    const DL: &str = "https://github.com/google-gemini/gemini-cli/releases/download";

    fn release(tag: &str, assets: &[&str], extra: &str) -> String {
        let assets: Vec<String> =
            assets.iter().map(|a| format!(r#"{{"name": "{a}", "browser_download_url": "{DL}/{tag}/{a}"}}"#)).collect();
        format!(r#"{{"tag_name": "{tag}", {extra} "assets": [{}]}}"#, assets.join(", "))
    }

    fn latest() -> String {
        release("v0.71.1", &["gemini-cli-bundle.zip"], r#""draft": false, "prerelease": false,"#)
    }

    fn recent() -> String {
        format!(
            "[{}, {}, {}, {}, {}]",
            release("v0.72.0-preview.0", &[ARM], r#""draft": false, "prerelease": true,"#),
            release("v0.72.0", &[ARM], r#""draft": true, "prerelease": false,"#),
            latest(),
            release("v0.71.0", &[ARM, "gemini-darwin-x64-unsigned.zip"], r#""draft": false, "prerelease": false,"#),
            release("v0.70.0", &[ARM], r#""draft": false, "prerelease": false,"#),
        )
    }

    #[test]
    fn agents_gemini_latest_without_a_build_picks_the_newest_published_one_that_has_it() {
        let mut held = Held::default();
        let pick = decide(&latest(), || Ok(recent()), ARM, false, None, &mut held).unwrap().unwrap();
        assert_eq!(pick.release.tag, "v0.71.0");
        assert_eq!(pick.release.url, format!("{DL}/v0.71.0/{ARM}"));
        assert_eq!(pick.instead_of.as_deref(), Some("v0.71.1"));
        // an older one of ours is updated to it too
        assert!(decide(&latest(), || Ok(recent()), ARM, true, Some("v0.70.0"), &mut held).unwrap().is_some());
        // not settled until installed: the next pass asks again
        let asked = Cell::new(0);
        let again = decide(
            &latest(),
            || {
                asked.set(asked.get() + 1);
                Ok(recent())
            },
            ARM,
            false,
            None,
            &mut held,
        );
        assert!(again.unwrap().is_some());
        assert_eq!(asked.get(), 1);
    }

    #[test]
    fn agents_gemini_already_on_the_pick_installs_nothing_and_asks_once_per_latest() {
        let mut held = Held::default();
        let asked = Cell::new(0);
        let list = || {
            asked.set(asked.get() + 1);
            Ok(recent())
        };
        assert_eq!(decide(&latest(), list, ARM, true, Some("v0.71.0"), &mut held), Ok(None));
        assert_eq!(asked.get(), 1);
        assert_eq!(decide(&latest(), list, ARM, true, Some("v0.71.0"), &mut held), Ok(None));
        assert_eq!(asked.get(), 1, "the same latest is not looked into again");
        // a new latest is
        let newer = latest().replace("v0.71.1", "v0.71.2");
        assert_eq!(decide(&newer, list, ARM, true, Some("v0.71.0"), &mut held), Ok(None));
        assert_eq!(asked.get(), 2);
    }

    #[test]
    fn agents_gemini_with_no_build_anywhere_fails_once_per_latest() {
        let mut held = Held::default();
        let none = format!("[{}]", latest());
        let e = decide(&latest(), || Ok(none.clone()), ARM, true, Some("v0.60.0"), &mut held).unwrap_err();
        assert!(e.contains("v0.71.1") && e.contains(ARM), "{e}");
        let asked = Cell::new(false);
        let list = || {
            asked.set(true);
            Ok(none.clone())
        };
        assert_eq!(decide(&latest(), list, ARM, true, Some("v0.60.0"), &mut held), Ok(None));
        assert!(!asked.get());
        // with no gemini at all the list is asked again
        assert!(decide(&latest(), list, ARM, false, None, &mut held).is_err());
        assert!(asked.get());
    }

    #[test]
    fn agents_gemini_fallback_never_goes_below_what_is_installed() {
        let mut held = Held::default();
        let list = format!(
            "[{}, {}]",
            release("v0.71.2", &[ARM], r#""draft": false, "prerelease": false,"#),
            release("v0.73.0", &[ARM], r#""draft": false, "prerelease": false,"#),
        );
        // the highest version, not the first listed
        assert_eq!(decide(&latest(), || Ok(list.clone()), ARM, true, Some("v0.72.0"), &mut held).unwrap().map(|p| p.release.tag), Some("v0.73.0".into()));
        let older = format!("[{}]", release("v0.71.2", &[ARM], r#""draft": false, "prerelease": false,"#));
        let mut held = Held::default();
        assert_eq!(decide(&latest(), || Ok(older.clone()), ARM, true, Some("v0.72.0"), &mut held), Ok(None));
        // a tag that is not plain vMAJ.MIN.PATCH replaces nothing
        let mut held = Held::default();
        assert_eq!(decide(&latest(), || Ok(list.clone()), ARM, true, Some("v0.70.0-preview.1"), &mut held), Ok(None));
        let odd = older.replace("v0.71.2", "v0.80");
        let mut held = Held::default();
        assert_eq!(decide(&latest(), || Ok(odd), ARM, true, Some("v0.70.0"), &mut held), Ok(None));
        assert!(newer("v0.71.10", "v0.71.9") && !newer("v0.71.1", "v0.71.1") && !newer("v1.0.0", "v1.0.0.0"));
    }

    #[test]
    fn agents_gemini_a_latest_below_the_installed_one_is_not_installed() {
        let mut held = Held::default();
        let with = release("v0.71.2", &[ARM], r#""draft": false, "prerelease": false,"#);
        assert_eq!(decide(&with, || panic!("asked"), ARM, true, Some("v0.73.0"), &mut held), Ok(None));
        assert!(decide(&with, || panic!("asked"), ARM, true, Some("v0.71.0"), &mut held).unwrap().is_some());
    }

    #[test]
    fn agents_gemini_held_does_not_stop_a_reinstall_of_a_deleted_gemini() {
        let mut held = Held::default();
        let pick = decide(&latest(), || Ok(recent()), ARM, false, None, &mut held).unwrap().unwrap();
        held.installed(&pick);
        // installed: the same latest costs no request
        assert_eq!(decide(&latest(), || panic!("asked"), ARM, true, Some("v0.71.0"), &mut held), Ok(None));
        // deleted since: installed again
        assert!(decide(&latest(), || Ok(recent()), ARM, false, Some("v0.71.0"), &mut held).unwrap().is_some());
    }

    #[test]
    fn agents_gemini_latest_with_a_build_never_asks_for_the_list() {
        let mut held = Held::default();
        let with = release("v0.71.0", &[ARM], "");
        let pick = decide(&with, || panic!("asked"), ARM, true, Some("v0.70.0"), &mut held).unwrap().unwrap();
        assert_eq!((pick.release.tag.as_str(), pick.instead_of), ("v0.71.0", None));
        assert_eq!(decide(&with, || panic!("asked"), ARM, true, Some("v0.71.0"), &mut held), Ok(None));
    }

    #[test]
    fn agents_gemini_list_that_cannot_be_trusted_is_an_error_and_is_asked_again() {
        let mut held = Held::default();
        let limited = || Ok(r#"{"message": "API rate limit exceeded"}"#.to_string());
        assert!(decide(&latest(), limited, ARM, false, None, &mut held).is_err());
        let elsewhere = recent().replace("https://github.com/google-gemini/", "https://example.com/google-gemini/");
        let e = decide(&latest(), || Ok(elsewhere), ARM, false, None, &mut held).unwrap_err();
        assert!(e.contains("somewhere else"), "{e}");
        assert!(decide(&latest(), || Ok(recent()), ARM, false, None, &mut held).unwrap().is_some());
    }
}
