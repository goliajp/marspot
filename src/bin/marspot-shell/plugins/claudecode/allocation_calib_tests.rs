use super::*;
use marspot_agent::quota::Quant;

const T0: i64 = 1_795_716_000;

fn root(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("marspot-calib-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// The accounts `k` readings of five minutes after `T0`: panes asked
/// for three points an hour on each lose one.
fn reading(k: i64) -> (i64, [Quant; 2]) {
    let lost = 0.01 * k as f64 / 12.0;
    let h = k as f64 / 12.0;
    let q = |id: u8, r: f64, t: f64| Quant { id, r: r - lost, f: r - lost, t: t - h, tf: t - h, open: true, stale: false, window_unread: false, five: None };
    (T0 + k * 300, [q(1, 0.8, 100.0), q(2, 0.6, 50.0)])
}

/// The shell restarted every hour on the file goes on as one that never
/// stopped: the same factor, so the same speeds handed to the planner
/// right after each restart, and the same calibration at the end.
#[test]
fn allocation_calib_a_restarted_shell_goes_on_from_the_file() {
    let r = root("restart");
    let mut log = Vec::new();
    let mut straight = Planner::default();
    let (mut file, kept) = CalibFile::open(&r);
    assert!(kept.is_none(), "nothing kept before the first run");
    let mut shell = Planner::default();
    for k in 0..=12 * 9 {
        let (now, q) = reading(k);
        let (f, _) = straight.calibrate(now, &q, &[0.03, 0.03], false);
        if k % 12 == 7 {
            // the process stops after its last write and a new one reads the file
            let (f2, kept) = CalibFile::open(&r);
            file = f2;
            shell = Planner::default();
            shell.restore_calib(kept.expect("the file the last run wrote"));
        }
        let (g, _) = shell.calibrate(now, &q, &[0.03, 0.03], false);
        file.save(&shell, now, &mut log);
        // the factor scales every speed handed to the planner (`planner::scale`)
        assert_eq!(g, f, "the factor at reading {k}");
    }
    assert!((straight.calib().factor() - 1.0 / 3.0).abs() < 1e-6, "a window closed: {}", straight.calib().factor());
    assert_eq!(shell.calib().text(), straight.calib().text());
    assert!(log.is_empty(), "{log:?}");
    let _ = std::fs::remove_dir_all(&r);
}

/// The factor right after a restart is the one in force before it, and
/// the pane plan built on the state root starts from it.
#[test]
fn allocation_calib_the_pane_plan_starts_from_the_kept_factor() {
    let r = root("plan");
    let mut log = Vec::new();
    let mut before = Planner::default();
    let (mut file, _) = CalibFile::open(&r);
    for k in 0..=12 * 6 {
        let (now, q) = reading(k);
        before.calibrate(now, &q, &[0.03, 0.03], false);
        file.save(&before, now, &mut log);
    }
    let factor = before.calib().factor();
    assert!(factor < 0.5, "{factor}");
    let plan = super::super::PanePlan::new(&r);
    assert_eq!(plan.drive.calib().factor(), factor);
    assert_eq!(plan.drive.calib().text(), before.calib().text());
    let _ = std::fs::remove_dir_all(&r);
}
