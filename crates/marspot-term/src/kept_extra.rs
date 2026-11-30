//! What a kept pane carries beyond the six columns of its row: its code,
//! where it was shown and under which pane, whether its starter allowed
//! the folder trust dialog to be answered, and who that starter was.
//!
//! In `kept-panes.tsv` it is a line right under its row:
//! `@<TAB>code=1234 shadow=1 parent=77 trust=1 starter=5`, only the keys
//! that are set.  A build that reads rows of exactly six columns skips
//! that line, and a row with no such line reads as it always did.  A key
//! a build does not know, or a value that does not read, is skipped.

/// The first column of an extension line.
pub(crate) const MARK: &str = "@";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Extra {
    /// The pane's four-digit code: given to the pane opened again for
    /// the row when no other pane holds it.
    pub code: Option<u16>,
    /// A shadow pane (in no window), opened again as one under `parent`.
    pub shadow: bool,
    pub parent: Option<u64>,
    /// The starter asked for claude's folder trust dialog to be answered
    /// for this directory.
    pub trust_dir: bool,
    /// The pane that kept it, told when the pane waits at that dialog.
    pub starter: Option<u64>,
}

impl Extra {
    /// The extension line, newline included; empty when nothing is set.
    pub(crate) fn line(&self) -> String {
        let mut kv: Vec<String> = Vec::new();
        if let Some(c) = self.code {
            kv.push(format!("code={c}"));
        }
        if self.shadow {
            kv.push("shadow=1".into());
        }
        if let Some(p) = self.parent {
            kv.push(format!("parent={p}"));
        }
        if self.trust_dir {
            kv.push("trust=1".into());
        }
        if let Some(s) = self.starter {
            kv.push(format!("starter={s}"));
        }
        if kv.is_empty() { String::new() } else { format!("{MARK}\t{}\n", kv.join(" ")) }
    }

    /// The fields of an extension line's second column.
    pub(crate) fn parse(text: &str) -> Self {
        let mut e = Self::default();
        for (k, v) in text.split(' ').filter_map(|kv| kv.split_once('=')) {
            match k {
                "code" => e.code = v.parse().ok().filter(|c| (crate::pane_code::FIRST..=crate::pane_code::LAST).contains(c)),
                "shadow" => e.shadow = v == "1",
                "parent" => e.parent = v.parse().ok(),
                "trust" => e.trust_dir = v == "1",
                "starter" => e.starter = v.parse().ok(),
                _ => {}
            }
        }
        e
    }
}

/// The extension a line holds, when it is one.
pub(crate) fn of_line(line: &str) -> Option<Extra> {
    let (mark, rest) = line.split_once('\t')?;
    (mark == MARK && !rest.contains('\t')).then(|| Extra::parse(rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_extension_line_reads_back_and_never_has_six_columns() {
        let e = Extra { code: Some(4321), shadow: true, parent: Some(77), trust_dir: true, starter: Some(5) };
        let line = e.line();
        assert_eq!(line, "@\tcode=4321 shadow=1 parent=77 trust=1 starter=5\n");
        assert_eq!(line.trim_end().split('\t').count(), 2, "a reader of six columns skips it");
        assert_eq!(of_line(line.trim_end()), Some(e));
        assert_eq!(Extra::default().line(), "");
        let odd = of_line("@\tcode=12 later=x parent=y trust=1").unwrap();
        assert_eq!(odd, Extra { trust_dir: true, ..Extra::default() }, "a code out of range, a key not known, a parent that does not read");
        assert_eq!(of_line("cto\t/w\tclaude\t\t\t7"), None);
    }
}
