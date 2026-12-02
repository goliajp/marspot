use super::*;

const NOW: i64 = 1_000_000;

fn file(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("marspot-usage-waits-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("claude-waits.json")
}

#[test]
fn waits_two_passes_loaded_before_either_stores_keep_both_waits() {
    let path = file("two-passes");
    let mut first = Waits::load(&path);
    let mut second = Waits::load(&path);
    first.wait("a@x", NOW + 600);
    first.store(&path, NOW).unwrap();
    second.wait("b@x", NOW + 300);
    second.store(&path, NOW).unwrap();
    let kept = Waits::load(&path);
    assert_eq!(kept.until("a@x", NOW), Some(NOW + 600), "{}", kept.to_json());
    assert_eq!(kept.until("b@x", NOW), Some(NOW + 300), "{}", kept.to_json());
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn waits_a_store_keeps_the_later_wait_and_drops_the_ones_over() {
    let path = file("later");
    let mut other = Waits::load(&path);
    other.wait("a@x", NOW + 900);
    other.wait("old@x", NOW + 10);
    other.store(&path, NOW).unwrap();
    let mut ours = Waits::default();
    ours.wait("a@x", NOW + 100);
    ours.store(&path, NOW + 20).unwrap();
    let kept = Waits::load(&path);
    assert_eq!(kept.until("a@x", NOW + 20), Some(NOW + 900), "{}", kept.to_json());
    assert!(!kept.to_json().contains("old@x"), "{}", kept.to_json());
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}
