//! Twelve accounts of an agent, as a person sees them: two-digit
//! numbers in the pane badges, in the badge menus and in the accounts
//! panel are shown whole at display scale 1 and 2, and every list of
//! accounts puts 9 before 10.
//!
//! With `MARSPOT_SNAPSHOT_OUT` naming a directory, each scene is also
//! written there as `twelve_<scene>[.2x].png`, to be looked at.

use std::cell::RefCell;
use std::rc::Rc;

use super::{pane, scene_rgba, PaneSpec};
use super::super::density_kit;
use super::super::panel_snapshot_tests::{accounts_data, ACCOUNTS_NOW};
use crate::cc_usage::login::LoginFacts;
use crate::cc_usage::{CcAccount, CcModelLimit, CcUsage, CcWindow, CodexUsage, CxAccount};
use crate::font_cache::FontCache;
use crate::font_shape::ShapeOptions;
use crate::glyph_atlas::GlyphKey;
use crate::render_metal::{MetalRenderer, WindowRender};
use crate::session::SessionState;
use crate::ui::components::cc_usage_layout::{cards_and_timeline, Cell, Shape};
use crate::ui::components::cc_usage_modal::{self, CcUsageAccountRender, CcUsageRender};
use crate::ui::components::cc_usage_rows;
use crate::ui::components::cc_usage_surface::CcUsageSurface;
use crate::ui::components::context_menu_view::MenuRender;
use crate::ui::components::panel_chrome::PanelChrome;
use crate::ui::components::MenuItem;
use crate::ui::strings::{text, Arg};
use crate::ui::theme::spec::chrome;
use crate::ui::theme::PanelText;
use crate::ui::tree::preset;
use golia_ui_core::NodeId;
use marspot_term::language::LangId;

const SCALES: [f64; 2] = [1.0, 2.0];
const LANGS: [LangId; 3] = [LangId::En, LangId::Ja, LangId::ZhHans];

/// The scene as RGBA, kept under `MARSPOT_SNAPSHOT_OUT` when that is set.
fn keep(scene: &str, rgba: &[u8], w: u32, h: u32) {
    let Some(dir) = std::env::var_os("MARSPOT_SNAPSHOT_OUT") else { return };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("create MARSPOT_SNAPSHOT_OUT");
    let name = density_kit::scaled_name(&format!("twelve_{scene}"));
    crate::snapshot_kit::encode_png(&dir.join(format!("{name}.png")), rgba, w, h);
}

/// Badges the way the agents' plugins write them, the longest models
/// and efforts on the two-digit accounts.
const BADGES: [&str; 12] = [
    "P1@fable·max", "P2@opus-4-8·high", "P3@fable·max", "P4@sonnet-5", "P5@fable·max", "P6@opus-4-8",
    "P7@fable·high", "P8@fable·max", "P9@opus-4-8·high", "P10@fable·max", "P11@opus-4-8·high", "P12@sonnet-5·max",
];
const TITLES: [&str; 12] = ["p1", "p2", "p3", "p4", "p5", "p6", "p7", "p8", "p9", "p10", "p11", "p12"];

fn twelve_panes(badges: [&'static str; 12]) -> Vec<PaneSpec> {
    (0..12).map(|i| pane(TITLES[i], badges[i], SessionState::Idle)).collect()
}

/// The columns two frames of width `w` differ in inside `area` (x0,
/// x1, y0, y1), first and last.
fn changed_columns(a: &[u8], b: &[u8], w: usize, area: (usize, usize, usize, usize)) -> Option<(usize, usize)> {
    let px = (area.2..area.3).flat_map(|y| (area.0..area.1).map(move |x| (x, y))).filter(|&(x, y)| a[(y * w + x) * 4..(y * w + x) * 4 + 3] != b[(y * w + x) * 4..(y * w + x) * 4 + 3]);
    px.fold(None, |s, (x, _)| Some(s.map_or((x, x), |(lo, hi): (usize, usize)| (lo.min(x), hi.max(x)))))
}

/// Twelve panes in four columns, each with its account's badge: every
/// badge is drawn, from the cell it starts in to the cell it ends in at
/// the strip's right padding, at both display scales.  Against the same
/// window with no badges, the ink a badge adds starts in its first cell
/// and ends in its last, give or take a quarter cell of antialiasing.
#[test]
fn twelve_accounts_pane_badges_are_drawn_whole() {
    let Ok(mut renderer) = MetalRenderer::new_headless() else {
        eprintln!("SKIPPED: no Metal device");
        return;
    };
    for scale in SCALES {
        density_kit::at_scale(scale, || {
            let mut wr = WindowRender::new();
            let size = (1700, 1100);
            let (with, (w, h), layout) = scene_rgba(&mut renderer, &mut wr, None, size, (4, 3), &twelve_panes(BADGES), 0, |_, _, _| {}).expect("a frame");
            let (without, _, _) = scene_rgba(&mut renderer, &mut WindowRender::new(), None, size, (4, 3), &twelve_panes([""; 12]), 0, |_, _, _| {}).expect("a frame");
            keep("badges", &with, w, h);
            let cell_w = renderer.cell_dims().0;
            for (i, badge) in BADGES.iter().enumerate() {
                let r = layout.cells[i];
                let end = r.x + r.w - layout.padding;
                let start = end - crate::ui::core::text_fit::cells(badge) as f64 * cell_w;
                let area = (r.x as usize, (r.x + r.w) as usize, r.y_top as usize, (r.y_top + layout.cell_title_h) as usize);
                let (lo, hi) = changed_columns(&with, &without, w as usize, area).unwrap_or_else(|| panic!("at {scale}x {badge} is not drawn"));
                assert!(lo as f64 >= start - 0.25 * cell_w && (lo as f64) < start + cell_w, "at {scale}x {badge} starts at {lo}, not in its first cell from {start:.1}");
                assert!(hi as f64 <= end + 0.25 * cell_w && (hi as f64) > end - cell_w, "at {scale}x {badge} ends at {hi}, not in its last cell up to {end:.1}");
            }
        });
    }
}

/// claude's badge menu on a pane on P3 where claude and codex have
/// twelve accounts each and gemini its default one, and codex's on a
/// pane on P12: the rows the plugins send, and the core's helper row.
fn menus() -> [Vec<MenuItem>; 2] {
    let row = |label: String| MenuItem::entry(&label, 0);
    let claude = (1..=12u8).filter(|n| *n != 3).map(|n| text(Arg::SwitchToProfile(n)))
        .chain((1..=12).map(|n| text(Arg::HandOffTo(&format!("codex P{n}")))))
        .chain([text(Arg::HandOffTo("gemini")), text(Arg::HelpersOf(12))]);
    let codex = (1..=12u8).map(|n| text(Arg::ProfileRow { n, current: n == 12 }))
        .chain((1..=12).map(|n| text(Arg::HandOffTo(&format!("claude P{n}")))))
        .chain([text(Arg::HandOffTo("gemini"))]);
    [claude.map(row).collect(), codex.map(row).collect()]
}

/// A row label's width as the menu paints it.
fn label_width(font: &mut FontCache, label: &str) -> f64 {
    let size = GlyphKey::size_q_for(PanelText::Item.pt()) as f64 / 4.0;
    font.measure_ui_text_at_size(label, PanelText::Item.weight(), ShapeOptions::default(), size)
}

/// Every row of both badge menus is in the menu, and every label fits
/// its row inside the row's padding, so none is cut with an ellipsis:
/// in English, Japanese and Chinese, at both display scales.
#[test]
fn twelve_accounts_badge_menu_rows_fit_whole() {
    for lang in LANGS {
        crate::snapshot_kit::in_language(lang, menu_rows_fit);
    }
}

fn menu_rows_fit() {
    for scale in SCALES {
        density_kit::at_scale(scale, || {
            let mut font = FontCache::build().expect("font");
            let window = (1700.0 * scale, 1100.0 * scale);
            for items in menus() {
                let m = MenuRender::new((400.0 * scale, 120.0 * scale), 60.0 * scale, items.clone());
                m.surface.borrow_mut().lay_out(&mut font, &m, window);
                let s = m.surface.borrow();
                let (tree, layout) = (s.kept.surface.tree(), s.kept.surface.layout());
                let rows: Vec<(String, golia_ui_core::Rect)> = tree.nodes().iter().enumerate()
                    .filter(|(_, n)| n.leaf_tag == preset::MENU_ROW)
                    .map(|(i, n)| (tree.text_of(n).to_string(), layout.rect(NodeId(i as u32))))
                    .collect();
                let labels: Vec<&str> = items.iter().map(|it| it.label.as_str()).collect();
                assert_eq!(rows.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), labels, "at {scale}x: every row is in the menu");
                let pad = chrome::px(chrome::MENU_PAD_X);
                for (label, r) in &rows {
                    let room = r.w as f64 - 2.0 * pad;
                    let w = label_width(&mut font, label);
                    assert!(w > 0.0, "{label:?} measures nothing");
                    assert!(w <= room, "at {scale}x: {label:?} is {w:.1} wide in a row with room for {room:.1}");
                    assert!(r.x >= 0.0 && (r.x + r.w) as f64 <= window.0, "at {scale}x: {label:?} leaves the window");
                }
            }
        });
    }
}

/// The two menus drawn over the twelve panes, for the eye.
#[test]
fn twelve_accounts_badge_menus_drawn() {
    let Ok(mut renderer) = MetalRenderer::new_headless() else {
        eprintln!("SKIPPED: no Metal device");
        return;
    };
    for scale in SCALES {
        density_kit::at_scale(scale, || {
            let [claude, codex] = menus();
            let (rgba, (w, h), _) = scene_rgba(&mut renderer, &mut WindowRender::new(), None, (1700, 1100), (4, 3), &twelve_panes(BADGES), 2, |r, _, shape| {
                let l = shape.layout;
                r.set_context_menu(Some(MenuRender::new((60.0 * scale, l.top_inset + 30.0 * scale), l.top_inset, claude)));
            })
            .expect("a frame");
            keep("claude_menu", &rgba, w, h);
            let (rgba, (w, h), _) = scene_rgba(&mut renderer, &mut WindowRender::new(), None, (1700, 1100), (4, 3), &twelve_panes(BADGES), 11, |r, _, shape| {
                let l = shape.layout;
                r.set_context_menu(Some(MenuRender::new((l.window_w - 60.0 * scale, l.top_inset + 30.0 * scale), l.top_inset, codex)));
            })
            .expect("a frame");
            keep("codex_menu", &rgba, w, h);
        });
    }
}

/// A Claude account as the feed has it: `status` from the API, a week
/// and the Fable cap read.
fn claude_account(n: u8, status: &str) -> CcAccount {
    let reset = ACCOUNTS_NOW + (20 + n as i64 * 11) * 3_600;
    let util = (n % 5) as f64 * 0.25;
    CcAccount {
        name: format!("Claude {n}"),
        email: format!("acct{n}@example.jp"),
        status: status.into(),
        util_5h: None,
        util_7d: Some(util),
        reset_5h: None,
        reset_7d: Some(reset),
        model_limits: vec![CcModelLimit { label: "Fable".into(), util: Some(util * 0.8), reset: Some(reset), span_secs: Some(7 * 86_400) }],
        collected_at: ACCOUNTS_NOW - 60,
        limits_as_of: None,
        as_of_5h: None,
        as_of_7d: None,
        tier: String::new(),
        login: LoginFacts::default(),
        read_at_profile: None,
        account_id: None,
    }
}

fn other_account(name: &str, email: &str, status: &str) -> CxAccount {
    let week = |label: &str, util: f64, hours: i64| CcWindow { label: label.into(), util: Some(util), reset: Some(ACCOUNTS_NOW + hours * 3_600), span_secs: Some(7 * 86_400) };
    CxAccount { name: name.into(), email: email.into(), status: status.into(), windows: vec![week("astra", 0.64, 35), week("spark", 0.3, 129)], login: LoginFacts::default() }
}

/// Twelve Claude accounts, the two-digit ones at their limit, near it
/// and fine, then two Codex accounts and Gemini's default one, as the
/// panel makes their cards.
fn twelve_cards() -> Vec<CcUsageAccountRender> {
    let status = |n: u8| match n {
        10 => "rejected",
        11 => "allowed_warning",
        _ => "allowed",
    };
    let claude = CcUsage { generated_at: ACCOUNTS_NOW, accounts: (1..=12).map(|n| claude_account(n, status(n))).collect() };
    let others = CodexUsage {
        generated_at: ACCOUNTS_NOW,
        accounts: vec![other_account("Codex 1", "acct1@example.jp", "allowed"), other_account("Codex 2", "acct2@example.jp", "rejected"), other_account("Gemini", "acct3@example.jp", "allowed")],
    };
    cc_usage_rows::account_cards(Some(&claude), Some(&others), ACCOUNTS_NOW, |_, _, _| Vec::new())
}

/// The accounts panel with twelve Claude accounts, in a window where its
/// cards take one row and in one where they take several, at both
/// display scales: every card's name and address are laid out whole
/// (nothing is cut with an ellipsis anywhere in the panel), and the
/// timeline's name column has room for the longest name.
#[test]
fn twelve_accounts_quota_panel_names_are_whole() {
    let Ok(mut renderer) = MetalRenderer::new_headless() else {
        eprintln!("SKIPPED: no Metal device");
        return;
    };
    let panes = [pane("api", "P10@fable·max", SessionState::Idle), pane("web", "P12@opus-4-8", SessionState::Idle)];
    for scale in SCALES {
        for (scene, size) in [("panel_wide", (3400, 1500)), ("panel", (1700, 1300))] {
            density_kit::at_scale(scale, || {
                let cards = twelve_cards();
                let surface = Rc::new(RefCell::new(CcUsageSurface::default()));
                let mut timeline_cols = None;
                let (rgba, (w, h), _) = scene_rgba(&mut renderer, &mut WindowRender::new(), None, size, (2, 1), &panes, 1, |r, _, shape| {
                    let (_, updated_label, clock) = accounts_data();
                    let (cw, ch) = r.cell_dims();
                    let l = shape.layout;
                    let at = cc_usage_modal::panel_rect(cards.len(), 2, l.window_w, l.window_h, cw, ch, l.top_inset);
                    let content = PanelChrome::new(at, 0.0).content;
                    let timeline = cards_and_timeline(content, Cell { w: cw, h: ch, ascent: 0.0 }, &Shape::of(&cards)).1;
                    timeline_cols = timeline.map(|t| t.name_cols);
                    r.set_cc_usage(Some(CcUsageRender { rect: at, updated_label, accounts: cards.clone(), clock, pointer: None, surface: Rc::clone(&surface) }));
                })
                .expect("a frame");
                keep(scene, &rgba, w, h);
                let s = surface.borrow();
                let tree = s.kept.surface.tree();
                let texts: Vec<&str> = tree.nodes().iter().map(|n| tree.text_of(n)).filter(|t| !t.is_empty()).collect();
                for t in &texts {
                    assert!(!t.contains('…'), "{scene} at {scale}x: {t:?} is cut");
                }
                for c in &cards {
                    assert!(texts.contains(&c.name.as_str()), "{scene} at {scale}x: no card names {:?} whole", c.name);
                    assert!(texts.contains(&c.email.as_str()), "{scene} at {scale}x: no card gives {:?} whole", c.email);
                }
                let longest = cards.iter().map(|c| c.name.chars().count()).max().unwrap_or(0) as f64;
                let cols = timeline_cols.expect("the timeline has rows");
                assert!(cols >= longest, "{scene} at {scale}x: the timeline names have {cols:.1} columns, {longest} needed");
            });
        }
    }
}

/// The panel lists Claude accounts, then Codex and Gemini ones,
/// each agent's 9 before 10, whatever order the feeds came in.
#[test]
fn ten_after_nine_in_the_quota_panel_rows() {
    let row = |name: String| format!(r#"{{"name":"{name}","email":"","status":"allowed","utilization_5h":0.1,"utilization_7d":0.2,"reset_5h":1794300000,"reset_7d":1794800000,"model_limits":[],"collected_at":"2026-11-10T05:55:14+00:00"}}"#);
    let feed = |agent: &str| {
        let rows: Vec<String> = [10, 2, 12, 9, 1, 11, 3, 4, 5, 6, 7, 8].iter().map(|n| row(format!("{agent} {n}"))).collect();
        format!(r#"{{"generated_at":"2026-11-10T05:55:14+00:00","accounts":[{}]}}"#, rows.join(","))
    };
    let claude = crate::cc_usage::parse(&feed("Claude")).expect("claude");
    let codex = crate::cc_usage::parse_codex(&feed("Codex")).expect("codex");
    let gemini = crate::gemini_usage::rows(crate::cc_usage::parse(&feed("Gemini")).expect("gemini")).expect("gemini rows");
    let others = CodexUsage { generated_at: codex.generated_at, accounts: [codex.accounts, gemini.accounts].concat() };
    let cards = cc_usage_rows::account_cards(Some(&claude), Some(&others), ACCOUNTS_NOW, |_, _, _| Vec::new());
    let names: Vec<String> = cards.iter().map(|c| c.name.clone()).collect();
    let want: Vec<String> = ["Claude", "Codex", "Gemini"].iter().flat_map(|a| (1..=12).map(move |n| format!("{a} {n}"))).collect();
    assert_eq!(names, want);
}
