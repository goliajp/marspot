/// The updater tells an older release's build from the installed one by
/// this marker (`marspot_term::stage_age`); without it a release older
/// than the install would replace this binary alone.
#[test]
fn the_binary_names_its_build() {
    let bytes = std::fs::read(env!("CARGO_BIN_EXE_marspot-remote")).unwrap();
    let needle = b"MARSPOT_FP=";
    let at = bytes.windows(needle.len()).position(|w| w == needle).expect("a build marker");
    let rest = &bytes[at + needle.len()..][..64];
    let text = String::from_utf8_lossy(rest);
    let (marker, _) = text.split_once("|END").expect("a whole marker");
    let (sha, built) = marker.split_once('|').unwrap();
    assert!(!sha.is_empty());
    assert!(built.len() == 20 && built.ends_with('Z') && built.as_bytes()[10] == b'T', "a UTC build time: {built}");
}
