//! The name a program goes by, from its argv[0].

/// The program `argv0` names: its basename, up to the first space.
/// Claude Code's native install keeps each release as
/// `<data>/claude/versions/<version>` and starts itself again under that
/// path, so a program in a `claude/versions` directory is `claude`.
pub fn program_name(argv0: &str) -> &str {
    let path = argv0.split(' ').next().unwrap_or("");
    let mut parts = path.rsplit('/');
    let base = parts.next().unwrap_or(path);
    if parts.next() == Some("versions") && parts.next() == Some("claude") {
        return "claude";
    }
    base
}

#[cfg(test)]
mod tests {
    use super::program_name;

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
}
