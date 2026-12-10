//! Shell command lines typed into a pane on the user's behalf.

use std::time::Duration;

use super::pty_op::{PtyOp, Step};

/// How long the shell's output must stop for before the line is typed
/// after the interrupt: its new prompt has been drawn.
const PROMPT_QUIET: Duration = Duration::from_millis(300);
/// A shell that draws nothing this long after an interrupt is not one
/// to type a command at.
const PROMPT_WAIT: Duration = Duration::from_secs(5);

impl PtyOp {
    /// Type `line` into the pane's shell, on a line of its own.
    ///
    /// Whatever already sits on the shell's line runs with the command
    /// when the return arrives.  On 2026-11-15 that was a run of mouse
    /// reports typed in while claude exited, and zsh ran
    /// `35;3;1M35;2;2M…; printf …` -- each `;` a command, and `3` and
    /// `2` aliases for `cd -3` and `cd -2`.  So the line goes after an
    /// interrupt:
    ///
    /// - the tty itself discards its unread input when it turns `^C`
    ///   into SIGINT, whatever the shell or its keymap;
    /// - the shell abandons its line and draws a new prompt;
    /// - typing waits for that prompt, because input written before the
    ///   shell has taken the signal can go with the line it abandons;
    /// - a terminal left with `ISIG` off has no signal to give: the line
    ///   is killed with Ctrl-U instead (see `Step::or_prompt_kept`).
    ///
    /// Through the same input frame as every other typed byte, so an
    /// older core or session between here and the pty does the same.
    ///
    /// Both the interrupt and the line are for `shell` alone.  The run
    /// waits for the shell to hold its terminal before the interrupt,
    /// and ends without typing anything if another program holds it:
    /// `^C` would interrupt that program, and the line would be its
    /// input (2026-11-17: a codex resume line typed into claude, after
    /// claude's own redraw passed for the shell's new prompt).  The
    /// line is checked again at the moment it is written, since a
    /// program can take the terminal while the prompt is awaited.
    ///
    /// A run that takes a program down before the line first checks,
    /// right before the first such step, that ending it gives the shell
    /// its terminal: refused then, the program keeps running and the
    /// pane is not left at a bare prompt.
    pub fn shell_line(self, shell: i32, line: Vec<u8>, label: &'static str) -> Self {
        self.typed_after_interrupt(shell, line, label, None)
    }

    /// [`shell_line`](Self::shell_line), stopping instead if `guard`
    /// stops the run -- checked before the interrupt, which would reach
    /// a program that is back, and again right before the line, since
    /// one can come back while the prompt is awaited.
    pub fn shell_line_unless(self, shell: i32, line: Vec<u8>, label: &'static str, guard: Step) -> Self {
        self.step(guard.clone()).typed_after_interrupt(shell, line, label, Some(guard))
    }

    fn typed_after_interrupt(self, shell: i32, line: Vec<u8>, label: &'static str, guard: Option<Step>) -> Self {
        let op = self
            .shell_back_first(shell)
            .step(Step::await_shell(shell))
            .step(Step::send(b"\x03".to_vec()).named("clear_line").at_shell(shell))
            .step(Step::await_quiet(PROMPT_QUIET).timeout(PROMPT_WAIT).or_prompt_kept(shell).named("fresh_prompt"));
        let op = match guard {
            Some(g) => op.step(g),
            None => op,
        };
        op.step(Step::send(line).named(label).at_shell(shell))
    }
}

/// A shell command line built from parts that are checked, not hoped
/// about.
///
/// The hand-written version of this was `format!("CLAUDE_CONFIG_DIR='{}'
/// claude --resume {}\r", dir, uuid)` with a separate "is this dir
/// safe?" predicate that the caller had to remember to call.  Here the
/// check is the constructor: an unsafe value cannot reach the line.
pub struct PtyCommand {
    program: String,
    /// In the order they were given.  A flag and its value are
    /// adjacent on the line or they are not a flag and its value --
    /// keeping quoted arguments in a list of their own put
    /// `--settings` next to `--resume` and the document at the end.
    args: Vec<Arg>,
    env: Vec<(String, String)>,
    /// Where the line runs, when it matters which directory that is.
    dir: Option<String>,
    clear_first: bool,
}

enum Arg {
    Bare(String),
    Quoted(String),
    Text(String),
}

impl PtyCommand {
    pub fn new(program: impl Into<String>) -> Self {
        Self {
            dir: None,
            program: program.into(),
            args: Vec::new(),
            env: Vec::new(),
            clear_first: false,
        }
    }

    pub fn arg(mut self, a: impl Into<String>) -> Self {
        self.args.push(Arg::Bare(a.into()));
        self
    }

    /// An argument wrapped in single quotes.
    ///
    /// `shell_safe` rejects the whole class of expansion characters,
    /// which is right for a bare word and wrong for a JSON document --
    /// `--settings '{"hooks":…}'` is a legitimate argument that can
    /// never pass it. Inside single quotes a shell expands nothing, so
    /// the only character that matters is the single quote itself, and
    /// that is still refused rather than escaped. Same rule as `env`,
    /// narrower proof.
    pub fn quoted_arg(mut self, a: impl Into<String>) -> Self {
        self.args.push(Arg::Quoted(a.into()));
        self
    }

    /// An argument taken whole whatever it holds: single-quoted, a
    /// single quote in it written `'\''`; one with a newline, a tab or
    /// another control character in `$'…'`, so the shell's line editor
    /// is never typed a return or a completion key.
    pub fn text_arg(mut self, a: impl Into<String>) -> Self {
        self.args.push(Arg::Text(a.into()));
        self
    }

    /// `KEY='value'` in front of the command.  A value that could break
    /// out of its quoting is **refused**, not escaped: a path that
    /// strange is not one to guess about, and the caller gets `None`
    /// rather than a line that does something else.
    pub fn env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    /// Run the command from `dir`.
    ///
    /// For a command that resumes something: a `claude --resume` is
    /// answered from the shell's working directory, and claude binds
    /// the session it reopens to *that* directory -- its project rules
    /// and its hooks come from there. A pane whose shell has been
    /// `cd`-ed somewhere else since the session started therefore
    /// reopens it under a different project, and the only sign is that
    /// the pane's title changes. Seen on the real machine: a torajs
    /// session came back as `devops`, loading devops's rules.
    ///
    /// A directory that could break out of its quoting is refused the
    /// way an env value is, and a `None` leaves the line as it was --
    /// running where the shell stands, which is today's behaviour.
    pub fn in_dir(mut self, dir: Option<impl Into<String>>) -> Self {
        self.dir = dir.map(Into::into);
        self
    }

    /// Wipe the screen as the line's first act.
    ///
    /// The typed line is echoed by the shell; behind a screen hold
    /// nobody watches that happen, but it is still there when the hold
    /// lifts.  Erasing the display first leaves the pane showing only
    /// what the command itself paints.  `\033[2J` and nothing else —
    /// `\033[3J` would take the scrollback with it, and the scrollback
    /// is the user's.
    pub fn clear_screen_first(mut self, on: bool) -> Self {
        self.clear_first = on;
        self
    }

    /// The bytes to type, or `None` if any part is unsafe to quote.
    pub fn to_bytes(&self) -> Option<Vec<u8>> {
        let mut line = String::new();
        if self.clear_first {
            line.push_str("printf '\\033[H\\033[2J'; ");
        }
        // A subshell, so the directory this runs in is not left behind
        // on the person's prompt: they did not ask to be moved. `&&`
        // and not `;` because a cd that fails must not be followed by a
        // resume in the wrong place, which is the thing this is for.
        // `exec` keeps the process tree the shape the scanner expects
        // -- the program a direct child of the pane's shell.
        if let Some(d) = &self.dir {
            if !quotable(d) {
                return None;
            }
            line.push_str(&format!("( cd '{d}' && "));
        }
        for (k, v) in &self.env {
            if !shell_safe(k) || !shell_safe(v) {
                return None;
            }
            line.push_str(&format!("{k}='{v}' "));
        }
        // After the assignments, never before them: `exec FOO=bar cmd`
        // asks the shell to run a program called `FOO=bar`, and both
        // sh and zsh answer "command not found". Written the wrong way
        // round, every switch ran a subshell that exited 127 and then
        // waited twenty seconds for a claude that was never started.
        if self.dir.is_some() {
            line.push_str("exec ");
        }
        if !shell_safe(&self.program) {
            return None;
        }
        line.push_str(&self.program);
        for a in &self.args {
            match a {
                Arg::Bare(a) => {
                    if !shell_safe(a) {
                        return None;
                    }
                    line.push(' ');
                    line.push_str(a);
                }
                Arg::Quoted(q) => {
                    // Everything a shell could act on is inert between
                    // single quotes; a single quote is not, and is
                    // refused rather than escaped.
                    if q.is_empty() || q.contains(['\'', '\n', '\r']) {
                        return None;
                    }
                    line.push_str(" '");
                    line.push_str(q);
                    line.push('\'');
                }
                Arg::Text(t) => {
                    line.push(' ');
                    text(&mut line, t);
                }
            }
        }
        if self.dir.is_some() {
            line.push_str(" )");
        }
        line.push('\r');
        Some(line.into_bytes())
    }
}

fn text(line: &mut String, t: &str) {
    if !t.chars().any(char::is_control) {
        line.push('\'');
        line.push_str(&t.replace('\'', "'\\''"));
        line.push('\'');
        return;
    }
    // a quote and a `!` as hex: bash 3.2 expands history inside $'...'
    line.push_str("$'");
    for ch in t.chars() {
        match ch {
            '\\' => line.push_str("\\\\"),
            '\'' => line.push_str("\\x27"),
            '!' => line.push_str("\\x21"),
            '\n' => line.push_str("\\n"),
            '\t' => line.push_str("\\t"),
            '\r' => line.push_str("\\r"),
            c if c.is_control() => {
                for b in c.encode_utf8(&mut [0; 4]).bytes() {
                    line.push_str(&format!("\\x{b:02x}"));
                }
            }
            c => line.push(c),
        }
    }
    line.push('\'');
}

/// A value that survives being wrapped in single quotes.
///
/// Weaker than [`shell_safe`] on purpose, and for a different job: a
/// directory name may legitimately contain `$`, `&` or a space, and
/// inside single quotes none of them mean anything. What it cannot
/// contain is the quote itself, or a newline that would end the line.
pub fn quotable(s: &str) -> bool {
    !s.is_empty() && s.len() <= 1024 && !s.contains(['\'', '\n', '\r'])
}

/// A value that can go on a command line without changing its meaning.
///
/// Rejects rather than escapes, and rejects the whole class: quotes,
/// newlines, backslashes, and the three shells' expansion characters.
pub fn shell_safe(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 512
        && !s.contains(['\'', '"', '\n', '\r', '\\', '$', '`', ';', '&', '|', '<', '>'])
}

#[cfg(test)]
#[path = "pty_command_tests.rs"]
mod tests;
