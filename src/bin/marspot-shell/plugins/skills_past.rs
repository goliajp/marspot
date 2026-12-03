//! The SHA-256 of every text written as a skill's file up to shell
//! 0.7.1329, the last build that wrote them beside the account
//! directories.  Frozen: what is written there is all it is read for
//! (`peerbus::lock_dirs`), and later builds write nothing there.

use marspot_peer::control::sha256;

pub(super) const TEXTS: &[(&str, &str, &str)] = &[
    ("marspot-helpers", "SKILL.md", "2f148eb8659bc5e4a9ae99b2ba2515536a94ce543083d3240ea7072216cbd44b"),
    ("marspot-helpers", "SKILL.md", "6afd0d9060a782b8b2465d0d723e2e92046b067f63b3ef101209d6731c7b023d"),
    ("marspot-helpers", "SKILL.md", "d22e6c2a7254d9cf1069860c5454c250c653507b256acbb151872f22e3a418ff"),
    ("marspot-helpers", "SKILL.md", "ab075dee615205064ea00c7c59a0ced09ba6d14c1aadc9297613e2bb1c0a454e"),
    ("marspot-helpers", "SKILL.md", "29b209b668711b25eb25182cf48ddcbba00d8fddedff00148e25e1d0a1a1f6ed"),
    ("marspot-helpers", "SKILL.md", "742e5e6f0b38939d5c2b77d59c882b8f1fa15bae883e88afa7cda5d2d58a4371"),
    ("marspot-helpers", "SKILL.md", "26e5b23afdc6b19ea366f05104bfc7171942eb69e89c28d87f5dda8045e928d9"),
    ("marspot-helpers", "SKILL.md", "3d782e81bc970f637e912e74e289f53ad28c8895cc45ce62020769885dd855d1"),
    ("marspot-panes", "SKILL.md", "94139d7b203dedab4e2479c94183fb30fe9ad7d04411fe5cc1ee9f33ba10cd6c"),
    ("marspot-panes", "SKILL.md", "092999212d0f5c39a0402eb729532b181d4a46e76557823c9b28067fe8ea4a26"),
    ("marspot-panes", "SKILL.md", "7a2e10d6cc13b5b6dfe3cd94a95ebdee1835f277f37d9836d5ac28b456bfcf05"),
    ("marspot-panes", "SKILL.md", "4279d2ea9482f136c051e4e8c2d5adb4905388ebc7e9f17c2e761114421764a7"),
    ("marspot-panes", "SKILL.md", "997a405051ef1fb510a54f7ccafdf75a09938a04d91d0f0a200146d4f9e04968"),
    ("marspot-panes", "SKILL.md", "4adeb1c00f9f2c24bd3130efbe03ff1763bde10dffcef315a8d8f3a015f062e4"),
    ("marspot-panes", "SKILL.md", "a16e5f0341ffae24c1cebdd00881e5466e2f21851eb3fdaf5cc81b69bf3870ed"),
    ("marspot-panes", "SKILL.md", "2519133476b0c65d92b05f2ab05ab704b91a7a3ac7420ead6d45d4c1e0c538fb"),
    ("marspot-panes", "SKILL.md", "d588fce0a27e2c7445b2a549f894836a40c8a49c8bc96cc54a09abbcb654af57"),
    ("marspot-panes", "SKILL.md", "0b35456d5c26c9761fba359aa7f5ede7d64b1b5454213eb8422fbb71b7b0c978"),
    ("marspot-profiles", "SKILL.md", "b72d488c15db33bb96b37d8b2530ec81aa5c733f7d922355f2935bef85ac9a6f"),
    ("marspot-profiles", "SKILL.md", "f94c2f0f9af140532729e1c11856eb95677ea0e67419387510cba7277351ab68"),
    ("marspot-profiles", "SKILL.md", "3e0d2248df213dcea4f2683a57c3942a230009c5f4d29a2bdd56af92ba41c616"),
    ("marspot-profiles", "profiles.sh", "21f6e35970e6ee01ff8fdea46b95598b90bb185a67e76597bc20ed494bc8af9b"),
    ("marspot-profiles", "profiles.sh", "484390238741c6a25794c0320c900cf5eba4cfe8ebc09c3d4964e85a9a131e09"),
    ("marspot-profiles", "profiles.sh", "b9eaf556ae877108bc63881a5f925179ab52dd3faef1fc5973dab42f03f6f39a"),
];

/// Whether `texts` has `bytes` as the file `name` of `skill`.
pub(super) fn has(texts: &[(&str, &str, &str)], skill: &str, name: &str, bytes: &[u8]) -> bool {
    let sum = sha256::hex_prefix(bytes, 64);
    texts.contains(&(skill, name, sum.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skills_past_text_is_known_by_its_sum_under_its_own_name_only() {
        let abc = [("s", "f", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")];
        assert!(has(&abc, "s", "f", b"abc"));
        assert!(!has(&abc, "s", "f", b"abcd") && !has(&abc, "s", "g", b"abc") && !has(&abc, "t", "f", b"abc"));
    }

    /// The last texts of the frozen list, which need not be the
    /// compiled-in ones any more.
    #[test]
    fn skills_past_knows_the_last_texts_without_the_compiled_in_ones() {
        let last: [(&str, &[u8]); 3] = [
            ("marspot-helpers", include_bytes!("fixtures/skills-0.7.1316/marspot-helpers.md")),
            ("marspot-panes", include_bytes!("fixtures/skills-0.7.1316/marspot-panes.md")),
            ("marspot-profiles", include_bytes!("fixtures/skills-0.7.1316/marspot-profiles.md")),
        ];
        for (skill, text) in last {
            assert!(has(TEXTS, skill, "SKILL.md", text), "{skill}");
        }
    }

    #[test]
    fn skills_past_names_only_files_that_are_shipped() {
        for (skill, name, sum) in TEXTS {
            assert!(crate::plugins::skills::all_files().any(|(s, n, ..)| (s, n) == (*skill, *name)), "{skill}/{name}");
            assert!(sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)), "{sum}");
        }
    }
}
