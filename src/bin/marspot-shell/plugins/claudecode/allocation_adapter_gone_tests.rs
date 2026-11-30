//! The use a pane read before it went is written before its end.

use super::*;

#[test]
fn allocation_use_read_before_a_pane_goes_is_written_with_it() {
    let d = dir("gone-used");
    let t = dir("gone-used-transcript");
    fs::create_dir_all(&t).unwrap();
    let file = t.join("s.jsonl");
    fs::write(&file, reply("m0", 10, "2026-11-24T14:00:00Z")).unwrap();
    let mut p = pane(1, 1, false);
    p.transcript = Some(file.clone());
    let mut a = Allocation::new(d.clone());
    assert_eq!(step(&mut a, &d, &snap(NOW, vec![p.clone()], vec![1])), ["bound", "busy"]);
    let mut f = fs::OpenOptions::new().append(true).open(&file).unwrap();
    std::io::Write::write_all(&mut f, reply("m1", 3000, "2026-11-24T14:30:50Z").as_bytes()).unwrap();
    assert!(step(&mut a, &d, &snap(NOW + 10, vec![p.clone()], vec![1])).is_empty(), "held until five minutes have passed");
    assert_eq!(step(&mut a, &d, &snap(NOW + 20, Vec::new(), Vec::new())), ["used", "bound"], "the held use goes out before the pane does");
    assert!(lines(&d).iter().any(|l| l.ends_with("\tplain\tmodel=claude-opus-5-5 cell=1795530600 in=5000 cc5m=0 cc1h=0 cr=0 out=3000")));
    fs::remove_dir_all(&d).unwrap();
    fs::remove_dir_all(&t).unwrap();
}
