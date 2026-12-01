use super::*;

const RECORDED: &str = include_str!("switch_rules.txt");

/// The table as the design writes it, cell by cell, kept apart from
/// `RULES` so a change to either shows here.
const WRITTEN: &str = "\
A1 countdown hold hold countdown hold countdown hold
A2 countdown hold hold countdown hold countdown hold
A3 hold hold hold hold hold hold hold
A4 countdown hold hold hold hold countdown hold
A5 countdown hold hold hold hold countdown hold
A6 countdown hold hold hold hold countdown hold
A7 countdown hold hold hold hold countdown hold
A8 direct n/a hold direct hold direct hold
A9 direct n/a hold n/a n/a hold direct
B1 countdown hold hold countdown hold countdown hold
B2 countdown hold hold hold hold countdown hold
B3 countdown hold hold countdown hold countdown hold
C1 countdown hold hold countdown hold countdown hold
D1 countdown hold hold countdown hold countdown hold
D2 countdown hold hold hold hold countdown hold
M1 direct direct direct direct direct direct after_lock
M2 direct direct direct direct direct direct after_lock
M3 direct direct direct direct direct direct after_lock
M4 direct direct direct direct direct direct after_lock
";

/// A person in `col` alone, since 100.
fn only(col: Col) -> PersonState {
    let mut p = PersonState::default();
    let slot = match col {
        Col::P0 => return p,
        Col::P1 => &mut p.started_by_hand,
        Col::P2 => &mut p.picked,
        Col::P3 => &mut p.at_work,
        Col::P4a => &mut p.logging_in,
        Col::P4b => &mut p.login_lapsed,
        Col::P5 => &mut p.locked,
    };
    *slot = Some(100);
    p
}

#[test]
fn every_one_of_the_133_cells_is_the_written_table_and_judges_as_it_says() {
    let lines: Vec<&str> = WRITTEN.lines().collect();
    assert_eq!(lines.len(), 19);
    let mut cells = 0;
    for (row, line) in Row::ALL.into_iter().zip(lines) {
        let words: Vec<&str> = line.split(' ').collect();
        assert_eq!(words[0], row.id());
        assert_eq!(words.len(), 8, "{line}");
        for (col, want) in Col::ALL.into_iter().zip(&words[1..]) {
            cells += 1;
            let c = cell(row, col);
            assert_eq!(c.word(), *want, "{} × {}", row.id(), col.id());
            let p = only(col);
            assert_eq!(p.col(), col);
            let v = may_move_unasked(row, &p);
            let expect = match (row.automatic(), c) {
                (false, _) => Verdict::Hold { col, why: Why::Asked },
                (true, Cell::Direct) => Verdict::Move(Permit { row, col, countdown: false }),
                (true, Cell::Countdown) => Verdict::Move(Permit { row, col, countdown: true }),
                (true, Cell::Hold) => Verdict::Hold { col, why: col.why() },
                (true, Cell::NotApplicable) => Verdict::Hold { col, why: Why::NotApplicable },
                (true, Cell::AfterLock) => panic!("an automatic row queues behind a lock: {}", row.id()),
            };
            assert_eq!(v, expect, "{} × {}", row.id(), col.id());
            if let Verdict::Move(permit) = &v {
                assert_eq!((permit.row(), permit.col()), (row, col));
            }
        }
    }
    assert_eq!(cells, 133);
}

#[test]
fn the_table_matches_its_golden_file() {
    assert_eq!(render(), RECORDED, "a cell changed: update switch_rules.txt with it");
}

#[test]
fn a_person_in_two_states_is_judged_in_the_earlier_column() {
    let order = [Col::P5, Col::P4a, Col::P1, Col::P2, Col::P4b, Col::P3];
    let mut pairs = 0;
    for (i, a) in order.into_iter().enumerate() {
        for b in order.into_iter().skip(i + 1) {
            let mut p = only(a);
            let q = only(b);
            p.started_by_hand = p.started_by_hand.or(q.started_by_hand);
            p.picked = p.picked.or(q.picked);
            p.at_work = p.at_work.or(q.at_work);
            p.logging_in = p.logging_in.or(q.logging_in);
            p.login_lapsed = p.login_lapsed.or(q.login_lapsed);
            p.locked = p.locked.or(q.locked);
            assert_eq!(p.col(), a, "{} with {}", a.id(), b.id());
            assert_eq!(p.since(a), Some(100));
            pairs += 1;
        }
    }
    // with P0, which holds only when nothing else does
    for c in order {
        assert_ne!(only(c).col(), Col::P0);
        pairs += 1;
    }
    assert_eq!(pairs, 21);
    assert_eq!(PersonState::default().col(), Col::P0);
    assert_eq!(PersonState::default().since(Col::P0), None);
}

#[test]
fn every_automatic_row_holds_for_a_pane_started_or_placed_by_hand_or_locked() {
    for row in Row::ALL.into_iter().filter(|r| r.automatic()) {
        for col in [Col::P1, Col::P2] {
            assert!(matches!(may_move_unasked(row, &only(col)), Verdict::Hold { .. }), "{} × {}", row.id(), col.id());
        }
        let locked = may_move_unasked(row, &only(Col::P5));
        // a cold restore is itself the lock it runs under
        assert_eq!(matches!(locked, Verdict::Move(_)), row == Row::A9, "{}", row.id());
    }
}
