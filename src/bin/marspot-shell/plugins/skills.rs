//! The agent skills marspot ships, kept in every agent's skills
//! directory.
//!
//! `marspot-profiles`: how to lay a machine out as one shared directory
//! plus one directory per account, which is the layout the profile
//! switch in the claudecode and codex plugins needs.  `marspot-panes`:
//! the `marspot-peer pane` command line, for a session the user started
//! by hand and so has no pane tools over MCP.  `marspot-helpers`: when to
//! hand work to a helper rather than a one-shot `exec`, over either the
//! MCP tools or `marspot-peer helper`.  Their files are compiled
//! in and written wherever they are missing or differ, so an update of
//! marspot updates the skills.
//!
//! Only an agent directory that already exists is written under: a
//! machine without codex does not get a `~/.codex`.

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use marspot_term::agent::AgentKind;

#[path = "skills_past.rs"]
mod past;

/// Skill name, and its files: file name, text, mode.
type Skill = (&'static str, &'static [(&'static str, &'static str, u32)]);

const SKILLS: &[Skill] = &[
    (
        "marspot-profiles",
        &[
            ("SKILL.md", include_str!("../../../../assets/skills/marspot-profiles/SKILL.md"), 0o644),
            ("resume.py", include_str!("../../../../assets/skills/marspot-profiles/resume.py"), 0o644),
            ("profiles.sh", include_str!("../../../../assets/skills/marspot-profiles/profiles.sh"), 0o755),
        ],
    ),
    ("marspot-panes", &[("SKILL.md", include_str!("../../../../assets/skills/marspot-panes/SKILL.md"), 0o644)]),
    ("marspot-helpers", &[("SKILL.md", include_str!("../../../../assets/skills/marspot-helpers/SKILL.md"), 0o644), ("going-on.md", include_str!("../../../../assets/skills/marspot-helpers/going-on.md"), 0o644)]),
];

/// Every file of every skill, under its skill's directory name.
fn all_files() -> impl Iterator<Item = (&'static str, &'static str, &'static str, u32)> {
    SKILLS.iter().flat_map(|(skill, files)| files.iter().map(move |(name, text, mode)| (*skill, *name, *text, *mode)))
}

/// Whether `skill` is the name of a skill marspot ships.
pub(crate) fn is_skill(skill: &str) -> bool {
    SKILLS.iter().any(|(s, _)| *s == skill)
}

/// Whether `bytes` is the file `name` of `skill` as compiled in, or one
/// of the frozen `past::TEXTS`.
pub(crate) fn wrote(skill: &str, name: &str, bytes: &[u8]) -> bool {
    all_files().any(|(s, n, text, _)| (s, n) == (skill, name) && (bytes == text.as_bytes() || past::has(past::TEXTS, skill, name, bytes)))
}

/// Bring every agent's copy of the skills in line with the compiled-in
/// one.  Returns lines worth logging: what was written, what failed.
pub(crate) fn reconcile() -> Vec<String> {
    // a sandbox shares the developer's HOME, and these are the
    // developer's own agent directories
    if std::env::var_os("MARSPOT_DEV_SANDBOX").is_some() {
        return Vec::new();
    }
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    let gemini_home = std::env::var_os("GEMINI_CLI_HOME").map(PathBuf::from);
    install_into(&skills_dirs(&home, gemini_home.as_deref()))
}

/// The skills directory of every agent config directory that exists,
/// each once.
///
/// Profile directories commonly symlink one shared `skills`;
/// canonicalising means it is written once rather than once per
/// profile.  A profile directory without a `skills` is skipped: the
/// profile script links `skills` in only after it has made the
/// directory, and a real directory created in between would make it
/// put the link inside that directory instead.
fn skills_dirs(home: &Path, gemini_home: Option<&Path>) -> Vec<PathBuf> {
    // `CLAUDE_CONFIG_DIR`, `CODEX_HOME` and `KIMI_CODE_HOME` name the
    // config directory itself; `GEMINI_CLI_HOME` names a home with
    // `.gemini` inside
    let mut configs: Vec<PathBuf> = gemini_home.map(|g| g.join(AgentKind::Gemini.home_name())).into_iter().collect();
    let mut profiles: Vec<PathBuf> = Vec::new();
    for k in AgentKind::ALL {
        configs.push(home.join(k.home_name()));
        let config = |d: PathBuf| if k == AgentKind::Gemini { d.join(k.home_name()) } else { d };
        profiles.extend(k.profile_dirs(home).into_iter().map(|(_, d)| config(d)));
    }
    configs.extend(profiles.iter().cloned());
    // the default directory is often a symlink to one of the profiles
    let profiles: Vec<PathBuf> = profiles.iter().filter_map(|p| p.canonicalize().ok()).collect();
    marspot_sort::all(&mut configs);
    let mut out: Vec<PathBuf> = Vec::new();
    for config in configs {
        let Ok(config) = config.canonicalize() else { continue };
        if !config.is_dir() {
            continue;
        }
        let skills = config.join("skills");
        // one that exists is followed to where it really is; a missing
        // one is created, except in a profile directory
        let skills = match skills.canonicalize() {
            Ok(s) => s,
            Err(_) if profiles.contains(&config) => continue,
            Err(_) => skills,
        };
        if !out.contains(&skills) {
            out.push(skills);
        }
    }
    out
}

/// The skills' files wherever `reconcile` keeps them.
pub(crate) fn files() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    let gemini_home = std::env::var_os("GEMINI_CLI_HOME").map(PathBuf::from);
    let dirs = skills_dirs(&home, gemini_home.as_deref());
    dirs.iter().flat_map(|d| all_files().map(move |(skill, name, _, _)| d.join(skill).join(name))).collect()
}

fn install_into(skills_dirs: &[PathBuf]) -> Vec<String> {
    let mut notes = Vec::new();
    for skills in skills_dirs {
        for (skill, name, text, mode) in all_files() {
            let path = skills.join(skill).join(name);
            match install_file(&path, text, mode) {
                Ok(true) => notes.push(format!("{}: written", path.display())),
                Ok(false) => {}
                Err(e) => notes.push(format!("{}: {e}", path.display())),
            }
        }
    }
    notes
}

/// True when the file had to be written.
fn install_file(path: &Path, text: &str, mode: u32) -> io::Result<bool> {
    if let (Ok(have), Ok(md)) = (fs::read(path), fs::metadata(path))
        && have == text.as_bytes()
        && md.permissions().mode() & 0o777 == mode
    {
        return Ok(false);
    }
    let dir = path.parent().expect("a file inside the skill directory");
    fs::create_dir_all(dir)?;
    // renamed into place: an agent reading the skill never sees half
    // of it
    let tmp = dir.join(format!(".{}.{}.tmp", path.file_name().expect("a file name").to_string_lossy(), std::process::id()));
    fs::write(&tmp, text)?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(mode))?;
    fs::rename(&tmp, path)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILES: &str = "marspot-profiles";

    fn text_of(skill: &str, name: &str) -> &'static str {
        all_files().find(|f| f.0 == skill && f.1 == name).expect("a compiled-in file").2
    }

    fn home() -> PathBuf {
        let d = std::env::temp_dir().join(format!("skills-{}", marspot_peer::rand::hex(6)));
        fs::create_dir_all(&d).unwrap();
        d.canonicalize().unwrap()
    }

    fn installed(skills: &Path) -> (PathBuf, PathBuf) {
        (skills.join(PROFILES).join("SKILL.md"), skills.join(PROFILES).join("profiles.sh"))
    }

    #[test]
    fn skills_missing_are_written_and_the_script_is_executable() {
        let h = home();
        fs::create_dir_all(h.join(".claude")).unwrap();
        let notes = install_into(&skills_dirs(&h, None));
        assert_eq!(notes.len(), 6, "{notes:?}");
        let (md, sh) = installed(&h.join(".claude/skills"));
        assert_eq!(fs::read_to_string(&md).unwrap(), text_of(PROFILES, "SKILL.md"));
        assert_eq!(fs::read_to_string(&sh).unwrap(), text_of(PROFILES, "profiles.sh"));
        assert_eq!(fs::metadata(&sh).unwrap().permissions().mode() & 0o777, 0o755);
        assert_eq!(fs::metadata(&md).unwrap().permissions().mode() & 0o777, 0o644);
        // nothing of the write is left beside them
        assert_eq!(fs::read_dir(md.parent().unwrap()).unwrap().count(), 3);
        fs::remove_dir_all(&h).unwrap();
    }

    /// What an agent keeps beside its directory under a name that
    /// begins the same is not written into, for any of the four.
    #[test]
    fn skills_are_not_written_into_what_is_no_account_directory() {
        let h = home();
        for k in AgentKind::ALL {
            for rest in ["-profile-1.lock", "-profile-", "-profile-2x"] {
                fs::create_dir_all(h.join(format!("{}{rest}", k.home_name())).join(".gemini")).unwrap();
            }
            fs::write(h.join(format!("{}-profile-3", k.home_name())), "").unwrap();
        }
        assert!(skills_dirs(&h, None).is_empty(), "{:?}", skills_dirs(&h, None));
        fs::remove_dir_all(&h).unwrap();
    }

    #[test]
    fn skills_identical_are_left_untouched() {
        let h = home();
        fs::create_dir_all(h.join(".codex")).unwrap();
        install_into(&skills_dirs(&h, None));
        let (md, sh) = installed(&h.join(".codex/skills"));
        let before = (fs::metadata(&md).unwrap().modified().unwrap(), fs::metadata(&sh).unwrap().modified().unwrap());
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(install_into(&skills_dirs(&h, None)).is_empty());
        let after = (fs::metadata(&md).unwrap().modified().unwrap(), fs::metadata(&sh).unwrap().modified().unwrap());
        assert_eq!(before, after);
        fs::remove_dir_all(&h).unwrap();
    }

    #[test]
    fn skills_that_differ_are_replaced() {
        let h = home();
        fs::create_dir_all(h.join(".claude")).unwrap();
        install_into(&skills_dirs(&h, None));
        let (md, sh) = installed(&h.join(".claude/skills"));
        fs::write(&md, "an older text").unwrap();
        fs::set_permissions(&sh, fs::Permissions::from_mode(0o644)).unwrap();
        let notes = install_into(&skills_dirs(&h, None));
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert_eq!(fs::read_to_string(&md).unwrap(), text_of(PROFILES, "SKILL.md"));
        assert_eq!(fs::metadata(&sh).unwrap().permissions().mode() & 0o777, 0o755);
        fs::remove_dir_all(&h).unwrap();
    }

    #[test]
    fn skills_are_not_installed_for_an_agent_that_is_absent() {
        let h = home();
        fs::create_dir_all(h.join(".claude")).unwrap();
        fs::create_dir_all(h.join("elsewhere")).unwrap();
        assert_eq!(skills_dirs(&h, None), vec![h.join(".claude/skills")]);
        // a GEMINI_CLI_HOME with no .gemini in it is not an agent directory either
        assert_eq!(skills_dirs(&h, Some(&h.join("elsewhere"))), vec![h.join(".claude/skills")]);
        install_into(&skills_dirs(&h, None));
        let mut names: Vec<_> =
            fs::read_dir(&h).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        marspot_sort::all(&mut names);
        assert_eq!(names, [".claude", "elsewhere"]);
        fs::remove_dir_all(&h).unwrap();
    }

    #[test]
    fn skills_shared_through_symlinks_are_written_once() {
        let h = home();
        for d in [".claude-shared/skills", ".claude-profile-1", ".claude-profile-2", ".codex-profile-1"] {
            fs::create_dir_all(h.join(d)).unwrap();
        }
        for p in [".claude-profile-1", ".claude-profile-2"] {
            std::os::unix::fs::symlink(h.join(".claude-shared/skills"), h.join(p).join("skills")).unwrap();
        }
        std::os::unix::fs::symlink(h.join(".claude-profile-1"), h.join(".claude")).unwrap();
        std::os::unix::fs::symlink(h.join(".codex-profile-1"), h.join(".codex")).unwrap();
        // the codex profile has no skills yet, also when reached through `.codex`
        let dirs = skills_dirs(&h, None);
        assert_eq!(dirs, vec![h.join(".claude-shared/skills")]);
        assert_eq!(install_into(&dirs).len(), 6);
        // reached through either profile, and still a symlink
        assert!(h.join(".claude-profile-2/skills").join(PROFILES).join("profiles.sh").is_file());
        assert!(h.join(".claude-profile-1/skills").symlink_metadata().unwrap().file_type().is_symlink());
        assert!(!h.join(".codex-profile-1/skills").exists());
        fs::remove_dir_all(&h).unwrap();
    }

    /// A new profile directory exists a moment before the profile script
    /// links its `skills` in; creating one then would make the link land
    /// inside it.
    #[test]
    fn skills_missing_in_a_profile_dir_are_skipped_until_the_symlink_appears() {
        let h = home();
        for d in [".claude-shared/skills", ".claude-profile-1", ".claude-profile-11"] {
            fs::create_dir_all(h.join(d)).unwrap();
        }
        std::os::unix::fs::symlink(h.join(".claude-shared/skills"), h.join(".claude-profile-1/skills")).unwrap();
        assert_eq!(install_into(&skills_dirs(&h, None)).len(), 6);
        assert!(!h.join(".claude-profile-11/skills").exists());
        std::os::unix::fs::symlink(h.join(".claude-shared/skills"), h.join(".claude-profile-11/skills")).unwrap();
        // the shared directory is complete already, so nothing is written twice
        assert_eq!(skills_dirs(&h, None), vec![h.join(".claude-shared/skills")]);
        assert!(install_into(&skills_dirs(&h, None)).is_empty());
        assert!(h.join(".claude-profile-11/skills").symlink_metadata().unwrap().file_type().is_symlink());
        assert!(!h.join(".claude-shared/skills/skills").exists());
        assert!(h.join(".claude-profile-11/skills").join(PROFILES).join("SKILL.md").is_file());
        fs::remove_dir_all(&h).unwrap();
    }

    /// A profile whose own `skills` is the first to appear gets the
    /// skills on the pass after it appears.
    #[test]
    fn skills_in_a_profile_dir_are_written_once_its_skills_appears() {
        let h = home();
        fs::create_dir_all(h.join(".claude-shared/skills")).unwrap();
        fs::create_dir_all(h.join(".claude-profile-11")).unwrap();
        assert!(skills_dirs(&h, None).is_empty());
        assert!(install_into(&skills_dirs(&h, None)).is_empty());
        std::os::unix::fs::symlink(h.join(".claude-shared/skills"), h.join(".claude-profile-11/skills")).unwrap();
        assert_eq!(install_into(&skills_dirs(&h, None)).len(), 6);
        assert!(install_into(&skills_dirs(&h, None)).is_empty());
        assert!(installed(&h.join(".claude-shared/skills")).0.is_file());
        fs::remove_dir_all(&h).unwrap();
    }

    #[test]
    fn skills_for_kimi_sit_in_each_kimi_home() {
        let h = home();
        for d in [".kimi-code", ".kimi-code-profile-2/skills", ".kimi-code-profile-3"] {
            fs::create_dir_all(h.join(d)).unwrap();
        }
        let dirs = skills_dirs(&h, None);
        assert_eq!(dirs, vec![h.join(".kimi-code/skills"), h.join(".kimi-code-profile-2/skills")]);
        install_into(&dirs);
        assert!(installed(&h.join(".kimi-code-profile-2/skills")).0.is_file());
        assert!(!h.join(".kimi-code-profile-3/skills").exists());
        fs::remove_dir_all(&h).unwrap();
    }

    #[test]
    fn skills_for_gemini_sit_one_level_down() {
        let h = home();
        for d in [".gemini", ".gemini-profile-2/.gemini/skills", ".gemini-profile-3", ".gemini-profile-4/.gemini", "g/.gemini"] {
            fs::create_dir_all(h.join(d)).unwrap();
        }
        let dirs = skills_dirs(&h, Some(&h.join("g")));
        assert_eq!(
            dirs,
            vec![h.join(".gemini/skills"), h.join(".gemini-profile-2/.gemini/skills"), h.join("g/.gemini/skills")]
        );
        install_into(&dirs);
        assert!(installed(&h.join(".gemini-profile-2/.gemini/skills")).0.is_file());
        assert!(!h.join(".gemini-profile-3/.gemini").exists());
        assert!(!h.join(".gemini-profile-4/.gemini/skills").exists());
        fs::remove_dir_all(&h).unwrap();
    }
    /// The pane-control skill goes to all four agents, each into its
    /// own skills directory, beside the profiles skill.
    #[test]
    fn skills_include_marspot_panes_for_all_four_agents() {
        let h = home();
        for d in [".claude", ".codex", ".gemini", ".kimi-code"] {
            fs::create_dir_all(h.join(d)).unwrap();
        }
        let dirs = skills_dirs(&h, None);
        assert_eq!(dirs.len(), 4, "{dirs:?}");
        install_into(&dirs);
        for skills in [".claude/skills", ".codex/skills", ".gemini/skills", ".kimi-code/skills"] {
            let md = h.join(skills).join("marspot-panes/SKILL.md");
            let text = fs::read_to_string(&md).unwrap();
            assert_eq!(text, text_of("marspot-panes", "SKILL.md"));
            assert!(text.starts_with("---\nname: marspot-panes\n"), "{text}");
            assert!(installed(&h.join(skills)).0.is_file(), "the profiles skill is still there");
        }
        fs::remove_dir_all(&h).unwrap();
    }

    /// It is read only when used, but it still enters the context then:
    /// short, and it documents only commands the command line accepts.
    #[test]
    fn skills_marspot_panes_is_short_and_names_real_commands() {
        let text = text_of("marspot-panes", "SKILL.md");
        assert!(text.len() <= 4096, "{} bytes", text.len());
        for sub in ["list", "open", "send", "keys", "run", "read", "resize", "place", "close", "audit"] {
            assert!(text.contains(&format!("marspot-peer pane {sub}")), "{sub}");
            assert!(marspot_peer::control::cli::USAGE.contains(&format!("marspot-peer pane {sub}")), "{sub}");
        }
        // handing work to another agent is the helpers skill's
        assert!(text.contains("`marspot-helpers` skill"));
    }

    /// The helpers skill goes to all four agents beside the other two.
    #[test]
    fn skills_include_marspot_helpers_for_all_four_agents() {
        let h = home();
        for d in [".claude", ".codex", ".gemini", ".kimi-code"] {
            fs::create_dir_all(h.join(d)).unwrap();
        }
        install_into(&skills_dirs(&h, None));
        for skills in [".claude/skills", ".codex/skills", ".gemini/skills", ".kimi-code/skills"] {
            let text = fs::read_to_string(h.join(skills).join("marspot-helpers/SKILL.md")).unwrap();
            assert_eq!(text, text_of("marspot-helpers", "SKILL.md"));
            assert!(text.starts_with("---\nname: marspot-helpers\n"), "{text}");
            assert!(h.join(skills).join("marspot-panes/SKILL.md").is_file());
        }
        fs::remove_dir_all(&h).unwrap();
    }

    /// Its description is what makes an agent load it, and its body
    /// documents only what the command line and the MCP tools accept.
    #[test]
    fn skills_marspot_helpers_triggers_and_names_real_arguments() {
        let text = text_of("marspot-helpers", "SKILL.md");
        // read whole into an agent's context whenever a trigger matches
        assert!(text.len() <= 5632, "{} bytes", text.len());
        let description = text.lines().find(|l| l.starts_with("description: ")).expect("a description");
        let triggers = ["Use before running `codex exec`", "gemini -p", "use codex / gemini / kimi / another claude", "have codex draw", "in parallel", "ask another agent", "用 codex"];
        for phrase in triggers.into_iter().chain(["run this with fable", "needs opus", "用 fable 跑", "需要 opus", "这个模型额度用完了", "marspot-peer run"]) {
            assert!(description.contains(phrase), "{phrase}");
        }
        let usage = marspot_peer::control::cli_helper::USAGE;
        for sub in ["start --agent", "list [--all]", "stop", "extend NAME --minutes N"] {
            assert!(text.contains(&format!("marspot-peer helper {sub}")), "{sub}");
            assert!(usage.contains(&format!("marspot-peer helper {sub}")), "{sub}");
        }
        for flag in ["--model", "--cwd", "--profile", "--mode", "--resume", "--budget", "--name", "--container", "--stop-at"] {
            assert!(text.contains(flag) && usage.contains(flag), "{flag}");
        }
        let run = marspot_peer::control::cli_run::USAGE;
        for part in ["marspot-peer run --agent claude|codex --model M", "--stop-at", "--batch"] {
            assert!(text.contains(part) && run.replace("MODEL", "M").contains(part), "{part}");
        }
        for tool in ["HelperStart", "Helpers", "HelperStop", "HelperExtend"] {
            assert!(text.contains(tool), "{tool}");
            assert!(marspot_peer::mcp_panes::TOOLS.iter().any(|(n, _)| *n == tool), "{tool}");
        }
        for arg in ["agent", "task", "cwd", "model", "profile", "mode", "resume", "budget_minutes", "name", "isolation", "stop_at"] {
            assert!(text.contains(&format!("`{arg}")), "{arg}");
        }
        // the answer fields it tells the caller to read
        for field in ["result_path", "others_in_cwd"] {
            assert!(text.contains(field), "{field}");
        }
    }
}
