//! What the helper panel and the sidebar show for each helper: the
//! short name of its model and the first line of its task.  Derived
//! from the table once per change of it or of a model its pane runs.
//!
//! A helper's title covers its plugin's only while it is in no window,
//! whose child it is or not.  The
//! host tells the shell a plugin's title once, not on every scan, so
//! what each plugin last said is kept here to go back to.

use marspot_term::id_hash::IdMap;
use std::sync::{Arc, Mutex};

use marspot_term::agent::short_label;

use super::table::{Helper, Table};
use super::SHARED;
use crate::agentsvc::looks;
use crate::pane_decls::PaneDecls;

type Titles = Arc<Vec<(u64, String)>>;

/// The table and the generation of running models the titles were last
/// made from, and the titles.
static LAST: Mutex<Option<(Arc<Table>, u64, Titles)>> = Mutex::new(None);
/// What each pane's plugin last titled it; one gone from the shell's
/// titles is dropped.
static PLUGINS: Mutex<Option<IdMap<u64, String>>> = Mutex::new(None);

/// Title each pane as its plugin said in `said`, and each helper in the
/// shadows by its task, whatever its agent's plugin says.
pub(crate) fn declare(decls: &mut PaneDecls<String>, said: impl Iterator<Item = (u64, String)>) {
    let mut plugins = PLUGINS.lock().unwrap_or_else(|p| p.into_inner());
    let plugins = plugins.get_or_insert_with(Default::default);
    plugins.retain(|sid, _| decls.declared(*sid).is_some());
    take_said(decls, plugins, said);
    let Some(titles) = titles().filter(|t| !t.is_empty()) else { return };
    let obs = crate::observe::shared().latest();
    declare_in(decls, plugins, &titles, |sid| obs.session(sid).is_some() && !crate::pane_control::in_window(sid));
}

/// What pane `sid`'s plugin last titled it.
pub(super) fn plugin_title(sid: u64) -> Option<String> {
    PLUGINS.lock().unwrap_or_else(|p| p.into_inner()).as_ref()?.get(&sid).cloned()
}

fn take_said(decls: &mut PaneDecls<String>, plugins: &mut IdMap<u64, String>, said: impl Iterator<Item = (u64, String)>) {
    for (sid, text) in said {
        decls.declare_ref(sid, &text);
        plugins.insert(sid, text);
    }
}

/// One in a window goes by its agent's plugin, as any pane there.
fn declare_in(
    decls: &mut PaneDecls<String>,
    plugins: &IdMap<u64, String>,
    titles: &[(u64, String)],
    is_shadow: impl Fn(u64) -> bool,
) {
    for (sid, title) in titles {
        if is_shadow(*sid) {
            decls.declare_ref(*sid, title);
        } else if decls.declared(*sid) == Some(title) {
            decls.declare(*sid, plugins.get(sid).cloned().unwrap_or_default());
        }
    }
}

/// Each helper's title.  None while there has been no helpers table.
fn titles() -> Option<Titles> {
    let table = SHARED.get()?.table();
    let generation = looks::generation();
    let mut last = LAST.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((of, at, titles)) = last.as_ref()
        && Arc::ptr_eq(of, &table)
        && *at == generation
    {
        return Some(Arc::clone(titles));
    }
    let titles: Titles = Arc::new(
        table.map.values().map(|h| (h.sid, title(h, looks::running_model(h.started.agent, h.sid)))).collect(),
    );
    *last = Some((table, generation, Arc::clone(&titles)));
    Some(titles)
}

/// `running`: the model its pane runs as its plugin read it, which
/// says more than the model it was started with (`opus` or `default`)
/// and follows a switch made in the pane.
fn title(h: &Helper, running: Option<String>) -> String {
    let s = &h.started;
    let mut out = short_label(s.agent, running.as_deref().unwrap_or(&s.model));
    if !s.task_line.is_empty() {
        out.push_str(" · ");
        out.push_str(&s.task_line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::table::Started;
    use super::*;
    use marspot_peer::control::{AgentKind, Isolation};

    #[test]
    fn helper_panel_titles_shadow_panes_alone() {
        let mut d = PaneDecls::new();
        let mut plugins = IdMap::default();
        let titles = [(7, "codex · a".to_string()), (8, "codex · b".to_string())];
        take_said(&mut d, &mut plugins, [(8, "spg".to_string())].into_iter());
        declare_in(&mut d, &plugins, &titles, |sid| sid == 7);
        assert_eq!(d.declared(7), Some(&titles[0].1));
        assert_eq!(d.declared(8).map(String::as_str), Some("spg"), "in a window: its plugin's");
        // moved to a window
        declare_in(&mut d, &plugins, &titles, |_| false);
        assert_eq!(d.declared(7).map(String::as_str), Some(""));
        assert_eq!(d.declared(8).map(String::as_str), Some("spg"));
    }

    /// The host tells the shell a plugin's title once: a helper moved to
    /// a window gets back what its plugin said while it was a shadow.
    #[test]
    fn helper_panel_title_moved_to_a_window_is_its_plugins_again() {
        let mut d = PaneDecls::new();
        let mut plugins = IdMap::default();
        let titles = [(7, "codex · a".to_string())];
        take_said(&mut d, &mut plugins, [(7, "spg".to_string())].into_iter());
        declare_in(&mut d, &plugins, &titles, |_| true);
        assert_eq!(d.declared(7), Some(&titles[0].1), "a shadow: its task");
        // later turns, the plugin saying nothing new
        declare_in(&mut d, &plugins, &titles, |_| true);
        take_said(&mut d, &mut plugins, std::iter::empty());
        declare_in(&mut d, &plugins, &titles, |_| false);
        assert_eq!(d.declared(7).map(String::as_str), Some("spg"));
        declare_in(&mut d, &plugins, &titles, |_| false);
        assert_eq!(d.declared(7).map(String::as_str), Some("spg"), "and stays so");
    }

    #[test]
    fn helper_panel_title_names_its_short_model_and_task() {
        let mut h = Helper::new(
            7,
            Started {
                parent: 1,
                caller: "claude".into(),
                agent: AgentKind::Codex,
                account: "P1".into(),
                model: "default".into(),
                mode: "auto".into(),
                isolation: Isolation::Host,
                budget_min: 60,
                task_line: "review the parser".into(),
                task_sha: String::new(),
                label: String::new(),
                title: String::new(),
                conv: None,
                root: None,
                stop_at: None,
                held_stop: false,
                class: None,
                cwd: None,
                pane: String::new(),
                choice: Default::default(),
            },
            0,
        );
        assert_eq!(title(&h, None), "codex · review the parser", "nothing known: the agent");
        h.started.model = "gpt-6-astra".into();
        assert_eq!(title(&h, None), "gpt6a · review the parser");
        h.started.task_line.clear();
        assert_eq!(title(&h, None), "gpt6a");
        h.started.agent = AgentKind::Claude;
        h.started.model = "opus".into();
        assert_eq!(title(&h, None), "opus", "an alias nothing resolved");
        assert_eq!(title(&h, Some("opus-5-5".into())), "opus5.5", "the model its pane runs");
        h.started.model = "claude-fable-5-2".into();
        assert_eq!(title(&h, None), "fable5.2");
    }
}
