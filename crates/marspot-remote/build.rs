// The commit and build time this binary names in its fingerprint
// (`MARSPOT_FP`, src/main.rs), as marspot-term's build script does for
// the binaries that link it.

use std::process::Command;

#[path = "../marspot-term/build_sha.rs"]
mod build_sha;

fn main() {
    let git = |args: &[&str]| {
        let out = Command::new("git").args(args).output().ok().filter(|o| o.status.success())?;
        String::from_utf8(out.stdout).ok()
    };
    let head = git(&["rev-parse", "--short=8", "HEAD"]);
    let dirty = git(&["status", "--porcelain"]).is_some_and(|s| !s.is_empty());
    let env = std::env::var("MARSPOT_GIT_SHA").ok();
    println!("cargo:rustc-env=MARSPOT_GIT_SHA={}", build_sha::choose(head.as_deref().map(str::trim), dirty, env.as_deref()));
    let now = Command::new("date").args(["-u", "+%Y-%m-%dT%H:%M:%SZ"]).output().expect("date");
    println!("cargo:rustc-env=MARSPOT_BUILD_TS={}", String::from_utf8_lossy(&now.stdout).trim());
    println!("cargo:rerun-if-env-changed=MARSPOT_GIT_SHA");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../marspot-term/build_sha.rs");
    build_sha::print_git_watch();
}
