//! The world the seeded random test of pane families runs in: two real
//! sessions shown in tall windows, the first under Claude with its own
//! list of subagents on the screen, and every step a path takes.

use marspot_term::id_hash::IdMap;
use super::super::keys_tests::claude_screen;
use super::super::*;
use crate::pane_control::Route;
use crate::shadows::tests::{drive, frame, shadow_opened, wait_done, wait_for};
use crate::window_state_tests::app_in;
use marspot::pane::ControlReach;
use marspot::shell_proto::{
    encode_pane_place, encode_pane_spawn, HelperStrip, PanePlace, PaneSpawn, PlaceWhere, StripAgent, StripRow, StripState,
};
use marspot_term::mailbox::Receiver;
use marspot_term::session_registry as reg;

/// A small deterministic generator: the same seed, the same steps.
pub(super) struct Rng(pub u64);

impl Rng {
    pub(super) fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }

    pub(super) fn pick(&mut self, from: &[u64]) -> Option<u64> {
        (!from.is_empty()).then(|| from[self.below(from.len())])
    }
}

pub(super) struct World {
    pub app: CoreApp,
    pub rx: Receiver<CoreEvent>,
    pub base: [u64; 2],
    root: std::path::PathBuf,
    req: u32,
    /// The steps taken, for a failure to say.
    pub ops: Vec<&'static str>,
    /// What the shell last said, by top pane: it says it again to a core
    /// swapped in.
    pub said: Vec<HelperStrip>,
    /// The run the shell gives each pane; a pane runs again when it grows.
    pub runs: IdMap<u64, u64>,
}

pub(super) fn all_panes(app: &CoreApp) -> Vec<u64> {
    let mut v: Vec<u64> =
        app.windows.iter().flat_map(|w| w.panes.iter()).chain(&app.shadows).filter_map(Pane::shelld_session_id).filter(|s| *s != 0).collect();
    v.sort_unstable();
    v
}

pub(super) fn parent_of(app: &CoreApp, sid: u64) -> Option<u64> {
    app.pane_control.shadows.family.parents.get(&sid).copied()
}

/// Where `sid` is drawn, if it is: its window and slot.
pub(super) fn drawn_at(app: &CoreApp, sid: u64) -> Option<(u32, usize)> {
    app.windows.iter().find_map(|w| {
        let i = w.panes.iter().position(|p| p.shelld_session_id() == Some(sid))?;
        w.layout.cells.get(i).filter(|c| c.w >= 1.0 && c.h >= 1.0).map(|_| (w.window_id, i))
    })
}

/// A window tall enough that each of its slots can take a strip.
fn tall(id: u32, panes: Vec<Pane>) -> WindowState {
    WindowState::new(id, panes, 0, 1, 1, 900.0, 1600.0)
}

/// A shell that draws Claude's box with `below` under it, then reads
/// lines until one says `q`.
fn claude_shell(dir: &std::path::Path, name: &str, below: &str) -> String {
    let screen = dir.join(format!("{name}.screen"));
    std::fs::write(&screen, claude_screen(60, "draft reply", below)).unwrap();
    let shell = dir.join(name);
    let script = format!("#!/bin/sh\ncat '{}'\nwhile IFS= read -r a; do [ \"$a\" = q ] && exit 0; done\n", screen.display());
    std::fs::write(&shell, script).unwrap();
    std::fs::set_permissions(&shell, <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755)).unwrap();
    shell.to_string_lossy().into_owned()
}

/// Claude's own list under its footer: `main` and a subagent at work.
const OWN_LIST: &str = "\r\n\r\n  ⏺ main\r\n  ◯ general-purpose  job                          1s";

impl World {
    pub(super) fn new(sb: &mut crate::boot_assembly_tests::Sandbox) -> Self {
        super::super::host_tests::turned_on(true);
        let (tx, rx) = marspot_term::mailbox::channel();
        let a = reg::allocate_next_session_id().unwrap();
        let b = reg::allocate_next_session_id().unwrap();
        sb.set("SHELL", &claude_shell(sb.dir(), "own-list", OWN_LIST));
        let pa = crate::spawn::spawn_l3_pane_with_cwd(60, 16, a, "", &tx).expect("real L3 spawn (is marspot-session built?)");
        sb.set("SHELL", &claude_shell(sb.dir(), "box", ""));
        let pb = crate::spawn::spawn_l3_pane_with_cwd(60, 16, b, "", &tx).expect("real L3 spawn");
        let mut app = app_in(sb.dir(), vec![tall(1, vec![pa]), tall(2, vec![pb])]);
        app.event_tx = tx;
        let root = sb.dir().to_path_buf();
        let mut w = World { app, rx, base: [a, b], root, req: 100, ops: Vec::new(), said: Vec::new(), runs: Default::default() };
        w.wait_reads();
        w.turn();
        w
    }

    pub(super) fn wait_reads(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            drive(&mut self.app, &self.rx);
            let sids = all_panes(&self.app);
            let slow: Vec<_> = sids
                .iter()
                .filter_map(|s| self.app.pane_by_sid_mut(*s).map(|p| (*s, p.session().pane_control_reach())))
                .filter(|(_, r)| *r != ControlReach::Reads)
                .collect();
            if slow.is_empty() {
                return;
            }
            assert!(Instant::now() < deadline, "sessions that never read pane control: {slow:?}, ops {:?}", self.ops);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// What a loop turn does, and a frame of every window.
    pub(super) fn turn(&mut self) {
        drive(&mut self.app, &self.rx);
        self.app.pane_control_tick();
        self.app.strips_tick();
        for wi in 0..self.app.windows.len() {
            self.app.windows[wi].panes.iter_mut().for_each(|p| {
                p.pump();
            });
            self.app.place_strips(wi);
        }
    }

    fn next_req(&mut self) -> u32 {
        self.req += 1;
        self.req
    }

    pub(super) fn open(&mut self, parent: u64, helper: bool) {
        let req_id = self.next_req();
        let m = PaneSpawn { req_id, shadow: true, no_focus: true, helper, new_window: false, parent_sid: parent,
            idle_s: 0, cols: 0, rows: 0, cwd: String::new() };
        let f = frame(MsgType::PaneSpawn, encode_pane_spawn(&m).unwrap());
        assert_eq!(self.app.route_pane_control(f), Route::Forwarded);
        shadow_opened(&mut self.app, &self.rx, req_id);
    }

    pub(super) fn place(&mut self, sid: u64, to: PlaceWhere, host_sid: u64) -> String {
        let req_id = self.next_req();
        let f = frame(MsgType::PanePlace, encode_pane_place(&PanePlace { req_id, sid, to, host_sid, force: false }));
        match self.app.route_pane_control(f) {
            Route::Forwarded => {
                let d = wait_done(&mut self.app, &self.rx, req_id);
                format!("{:?} {}", d.code, d.text)
            }
            r => format!("{r:?}"),
        }
    }

    /// The shell says what it lists: of the parents as they were, so
    /// late; now and then a pane under the wrong top pane.  Helpers'
    /// rows and plain panes' both; the first base pane is under Claude.
    pub(super) fn speak(&mut self, rng: &mut Rng) {
        let fam = &self.app.pane_control.shadows.family;
        let roots: Vec<u64> = all_panes(&self.app).into_iter().filter(|s| fam.count(*s) > 0).collect();
        let mut said = Vec::new();
        for root in roots {
            let mut rows = Vec::new();
            for k in fam.children(root) {
                let (told, plain) = (rng.below(4) != 0, rng.below(2) == 0);
                if told {
                    rows.push(row(k, self.runs.get(&k).copied().unwrap_or(k), plain));
                }
            }
            let parent_agent = if root == self.base[0] { StripAgent::Claude } else { StripAgent::Other };
            said.push(HelperStrip { batch: 1, rows, parent_agent, ..HelperStrip::empty(root) });
        }
        if let (Some(first), true) = (said.first_mut(), rng.below(3) == 0) {
            let b = self.base[1];
            first.rows.push(row(b, self.runs.get(&b).copied().unwrap_or(b), true));
        }
        for old in &self.said {
            if !said.iter().any(|s| s.root_sid == old.root_sid) {
                said.push(HelperStrip::empty(old.root_sid));
            }
        }
        for m in &said {
            self.app.take_helper_strip(m.clone());
        }
        self.app.take_helper_strip(HelperStrip::all_told());
        self.said = said;
    }

    /// A core starts again on the same sessions: with the shell's
    /// records said again (a swap) or not yet.  With `later`, only the
    /// first window is up when it first counts; the others are restored
    /// from their records after, and a swapping shell then says it told
    /// all.
    pub(super) fn restart(&mut self, swap: bool, later: bool) {
        let mut windows = std::mem::take(&mut self.app.windows);
        let rest = if later { windows.split_off(1) } else { Vec::new() };
        let restored: Vec<_> = rest.iter().map(|w| (w.frame_index, self.app.window_layout_record(w), w.window_id)).collect();
        drop(rest);
        let shadows = std::mem::take(&mut self.app.shadows);
        let tx = self.app.event_tx.clone();
        self.app = app_in(&self.root, windows);
        self.app.event_tx = tx;
        self.app.shadows = shadows;
        for wi in 0..self.app.windows.len() {
            self.app.rebuild_layout(wi);
        }
        if swap {
            for m in self.said.clone() {
                self.app.take_helper_strip(m);
            }
        }
        if !later {
            return;
        }
        self.app.helper_panel_tick();
        let mut sids = Vec::new();
        for (slot, record, id) in restored {
            sids.extend(record.panes.iter().filter(|p| p.sid != 0 && p.flags == 0).map(|p| p.sid));
            self.app.saved_windows.push_back((slot, record));
            self.app.adopt_window(id, 900.0, 1600.0, 1.0, Some(slot));
        }
        if swap {
            self.app.take_helper_strip(HelperStrip::all_told());
        }
        self.app.helper_panel_tick();
        let (app, rx) = (&mut self.app, &self.rx);
        wait_for("the restored windows' panes attached", || {
            drive(app, rx);
            sids.iter().all(|s| app.find_window_pane_by_sid(*s).is_some_and(|(wi, i)| app.windows[wi].panes[i].is_l3()))
        });
    }
}

/// The shell's row of pane `sid` in its run `run`: a plain pane's, or a
/// helper's that has ended.
pub(super) fn row(sid: u64, run: u64, plain: bool) -> StripRow {
    StripRow {
        sid, number: None, state: if plain { StripState::Idle } else { StripState::Exited }, agent: StripAgent::Other,
        gone: false, had_tool: true, plain, started_ms: run, worked_ms: 0, running_since_ms: None,
        ended_ms: (!plain).then_some(run), tokens: None, name: format!("p{sid}"), model: String::new(), task: String::new(),
    }
}
