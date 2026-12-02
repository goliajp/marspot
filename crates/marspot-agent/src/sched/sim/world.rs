//! The worlds: the fitted load with parameters changed, one row each in
//! `WORLDS`.  A world changes what the generator makes (`Load`), what
//! the planner is shown (`View`), or which accounts stay available
//! (`Loss`); the engine reads the last two.  Adding a world is adding a
//! row.

use super::r#gen::rng::Stream;

/// How a world's load is made.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    /// Generated from the fit with `Load`.
    Generated,
    /// The closed loop's old world, kept as a regression reference; the
    /// engine runs it, the generator makes nothing for it.
    OldLoop,
}

/// What the generator changes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Load {
    /// Every pane's use times this.
    pub use_scale: f64,
    /// Fable use times this, on top of `use_scale`.
    pub fable_scale: f64,
    /// Every points-metered pane's Fable share, in place of the drawn one.
    pub phi: Option<f64>,
    /// From this day on (0 is the first) one more project runs, a copy of
    /// the points-metered project whose busy-hour use has the median mean.
    pub new_project_day: Option<u32>,
    /// Weekly growth of all use, `g`; `None` keeps the fit's.
    pub growth: Option<f64>,
    /// The second windowed account starts as the first does and renews
    /// with it: two accounts worth the same, read with their own errors.
    pub twins: bool,
}

/// What the planner is shown: every pane speed times `bias`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub bias: f64,
}

/// Accounts lost for good: at a random time on `day` (0 is the first),
/// `accounts` accounts of the points-metered agent drawn at random stop serving.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Loss {
    pub day: u32,
    pub accounts: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct World {
    pub name: &'static str,
    pub source: Source,
    pub load: Load,
    pub view: View,
    pub loss: Option<Loss>,
}

const LOAD: Load = Load { use_scale: 1.0, fable_scale: 1.0, phi: None, new_project_day: None, growth: None, twins: false };
pub(super) const BASE: World = World { name: "base", source: Source::Generated, load: LOAD, view: View { bias: 1.0 }, loss: None };

pub const WORLDS: [World; 10] = [
    BASE,
    World { name: "short", load: Load { use_scale: 1.5, ..LOAD }, ..BASE },
    World { name: "slack", load: Load { use_scale: 0.5, ..LOAD }, ..BASE },
    World { name: "pure", load: Load { phi: Some(1.0), fable_scale: 2.0, ..LOAD }, ..BASE },
    World { name: "loss", loss: Some(Loss { day: 2, accounts: 2 }), ..BASE },
    World { name: "newproj", load: Load { new_project_day: Some(2), ..LOAD }, ..BASE },
    World { name: "bias*3", view: View { bias: 3.0 }, ..BASE },
    World { name: "bias/3", view: View { bias: 1.0 / 3.0 }, ..BASE },
    World { name: "twins", load: Load { twins: true, ..LOAD }, ..BASE },
    World { name: "old", source: Source::OldLoop, ..BASE },
];

pub fn world(name: &str) -> Option<&'static World> {
    WORLDS.iter().chain(&super::five::WORLDS).find(|w| w.name == name)
}

const DAY: i64 = 86_400;

impl Loss {
    /// When the accounts go and which, drawn from the world's own
    /// stream: `start` is the run's first second.
    pub fn draw(&self, world: &str, seed: u64, start: i64, accounts: &[String]) -> (i64, Vec<String>) {
        let mut s = Stream::new(world, seed, "loss");
        let at = start + i64::from(self.day) * DAY + (s.uniform() * DAY as f64) as i64;
        let mut left: Vec<String> = accounts.to_vec();
        let mut lost = Vec::new();
        while lost.len() < self.accounts && !left.is_empty() {
            lost.push(left.remove(s.below(left.len())));
        }
        (at, lost)
    }
}
