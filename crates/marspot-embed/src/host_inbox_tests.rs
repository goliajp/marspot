use super::*;

fn root() -> Root {
    let dir = std::env::temp_dir().join(format!("embed-inbox-{}-{}", std::process::id(), marspot_peer::rand::hex(4)));
    Root::new(dir).unwrap()
}

fn msg(text: &str) -> Incoming {
    Incoming { to: None, from: "tester".into(), from_class: Class::Prompting, text: text.into(), reply_to: Some("uds:/x".into()) }
}

#[test]
fn messages_keep_their_numbers_across_a_reopen_and_an_ack_moves_the_cursor() {
    let r = root();
    let mut s = Store::open(&r, 16, 1 << 20).unwrap();
    for t in ["a", "b", "c"] {
        s.append(msg(t)).unwrap();
    }
    let all = s.read(None, 10);
    assert_eq!(all.iter().map(|m| (m.id.0, m.text.as_str())).collect::<Vec<_>>(), vec![(1, "a"), (2, "b"), (3, "c")]);
    assert_eq!(s.read(Some(InboxId(1)), 1).iter().map(|m| m.id.0).collect::<Vec<_>>(), vec![2], "after and max");
    s.ack(InboxId(2)).unwrap();

    let mut s = Store::open(&r, 16, 1 << 20).unwrap();
    assert_eq!(s.read(None, 10).iter().map(|m| m.id.0).collect::<Vec<_>>(), vec![3], "the cursor survived");
    assert_eq!(s.append(msg("d")).unwrap(), InboxId(4), "a number is never given twice");
    s.ack(InboxId(99)).unwrap();
    assert!(s.read(None, 10).is_empty());
    let s = Store::open(&r, 16, 1 << 20).unwrap();
    assert_eq!(s.next, 5, "numbers go on after everything was read");
    std::fs::remove_dir_all(r.path()).unwrap();
}

#[test]
fn a_full_inbox_refuses_by_count_and_by_size_until_an_ack() {
    let r = root();
    let mut s = Store::open(&r, 2, 1 << 20).unwrap();
    s.append(msg("a")).unwrap();
    s.append(msg("b")).unwrap();
    assert!(matches!(s.append(msg("c")), Err(Refused::Full { count: 2, .. })));
    s.ack(InboxId(1)).unwrap();
    assert_eq!(s.append(msg("c")).unwrap(), InboxId(3));

    std::fs::remove_dir_all(r.path()).unwrap();
    let r = root();
    let mut s = Store::open(&r, 100, 300).unwrap();
    s.append(msg(&"x".repeat(100))).unwrap();
    assert!(matches!(s.append(msg(&"y".repeat(200))), Err(Refused::Full { count: 1, .. })));
    std::fs::remove_dir_all(r.path()).unwrap();
}
