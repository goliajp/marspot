//! The name a program goes by, from its argv[0].

/// The program a command line names: the basename of its first word.
/// For a process that rewrote its title, the first word is the name.
pub fn program_name(cmdline: &str) -> &str {
    program_name_of_path(cmdline.split(' ').next().unwrap_or(""))
}

/// The program the path `argv0` names, spaces and all.  Claude Code's
/// native install keeps each release as `<data>/claude/versions/<version>`
/// and starts itself again under that path, so a program in a
/// `claude/versions` directory is `claude`.
pub fn program_name_of_path(argv0: &str) -> &str {
    let mut parts = argv0.rsplit('/');
    let base = parts.next().unwrap_or(argv0);
    if parts.next() == Some("versions") && parts.next() == Some("claude") {
        return "claude";
    }
    base
}

#[cfg(test)]
mod tests {
    use super::{program_name, program_name_of_path};

    #[test]
    fn a_release_in_the_claude_versions_directory_is_claude() {
        assert_eq!(program_name("/Users/u/.local/share/claude/versions/2.1.335"), "claude");
        assert_eq!(program_name("/Users/u/.local/share/claude/versions/2.1.335 --resume x"), "claude");
        assert_eq!(program_name("claude"), "claude");
        assert_eq!(program_name("/opt/bin/claude"), "claude");
        assert_eq!(program_name("/x/versions/2.1.220"), "2.1.220");
        assert_eq!(program_name("/x/codex/versions/1.0"), "1.0");
        assert_eq!(program_name("/usr/bin/codex"), "codex");
        assert_eq!(program_name(""), "");
    }

    #[test]
    fn a_path_with_a_space_keeps_its_whole_name() {
        assert_eq!(program_name_of_path("/Users/u/My Tools/claude"), "claude");
        assert_eq!(program_name_of_path("/Users/u/My Tools/claude/versions/2.1.335"), "claude");
        assert_eq!(program_name("/Users/u/My Tools/claude"), "My");
    }
}
