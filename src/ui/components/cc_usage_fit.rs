//! Cutting a line of the accounts panel to the room it has.

/// Clip `s` to `cols` monospace columns, marking the cut with `…`.
/// Returns empty when there isn't room for at least a few glyphs —
/// a lone ellipsis carries no information and just adds noise.
#[cfg(test)]
pub(crate) fn fit_ellipsis(s: &str, cols: f64) -> String {
    let mut out = s.to_string();
    cut_to_columns(&mut out, cols);
    out
}

/// [`fit_ellipsis`] of what `s` holds, left in `s`.
pub(crate) fn cut_to_columns(s: &mut String, cols: f64) {
    let fit = cols.floor().max(0.0) as usize;
    if s.chars().count() <= fit {
        return;
    }
    if fit < 3 {
        return s.clear();
    }
    let end = s.char_indices().nth(fit - 1).map_or(s.len(), |(at, _)| at);
    s.truncate(end);
    s.push('…');
}

/// Clip `s` to `max_w` as `measure` measures it, marking the cut with
/// `…`.  For proportional text, where a character count says nothing
/// about width.  Empty when not even the mark fits.
#[cfg(test)]
pub(crate) fn fit_measured(s: &str, max_w: f64, measure: &mut dyn FnMut(&str) -> f64) -> String {
    let mut out = String::new();
    fit_measured_into(s, max_w, measure, &mut out);
    out
}

/// [`fit_measured`] written into `out`, which is cleared first.
pub(crate) fn fit_measured_into(s: &str, max_w: f64, measure: &mut dyn FnMut(&str) -> f64, out: &mut String) {
    out.clear();
    if measure(s) <= max_w {
        out.push_str(s);
        return;
    }
    // the first `keep` characters and the mark
    fn cut(s: &str, keep: usize, out: &mut String) {
        let end = s.char_indices().nth(keep).map_or(s.len(), |(at, _)| at);
        out.clear();
        out.push_str(&s[..end]);
        out.push('…');
    }
    // A longer prefix is never narrower, so the longest one that fits
    // can be searched for rather than walked down to.
    let (mut fits, mut over) = (0usize, s.chars().count());
    while over - fits > 1 {
        let mid = (fits + over) / 2;
        cut(s, mid, out);
        if measure(out) <= max_w { fits = mid } else { over = mid }
    }
    // The mark straight after a full stop or a space reads as four
    // dots, or as a mark that has come loose from its word.
    let keep = s.chars().take(fits).enumerate().filter(|(_, c)| !matches!(c, '.' | ' ')).last().map_or(0, |(i, _)| i + 1);
    cut(s, keep, out);
    if measure(out) > max_w {
        out.clear();
    }
}
