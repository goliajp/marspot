use super::*;
use marspot_peer::json::Value;

const NOW: i64 = 1_794_290_114;

fn home_with(n: &[u8]) -> marspot_term::test_env::TempDir {
    let dir = marspot_term::test_env::TempDir::new("usage-gemini-refused");
    for n in n {
        std::fs::create_dir_all(dir.path().join(format!(".gemini-profile-{n}"))).unwrap();
    }
    dir
}

fn row_of(body: &str, i: usize) -> Value {
    let v = marspot_peer::json::parse(body).unwrap();
    v.get("accounts").unwrap().arr()[i].clone()
}

fn refused(profile: u8, scope: Scope, at: i64, resets: Option<i64>) -> Refused {
    Refused { profile, scope, at, resets }
}

#[test]
fn each_home_is_a_row_with_nothing_read() {
    let dir = marspot_term::test_env::TempDir::new("usage-gemini");
    let home = dir.path();
    assert!(accounts(home, NOW).is_empty(), "no gemini here");
    std::fs::create_dir_all(home.join(".gemini")).unwrap();
    let names = |v: Vec<Account>| v.into_iter().map(|a| a.name).collect::<Vec<_>>();
    assert_eq!(names(accounts(home, NOW)), ["Gemini"]);
    for n in [2, 1] {
        std::fs::create_dir_all(home.join(format!(".gemini-profile-{n}"))).unwrap();
    }
    assert_eq!(names(accounts(home, NOW)), ["Gemini 1", "Gemini 2"]);

    let rows = with_refusals(accounts(home, NOW), &[], &Heard::default(), NOW);
    let body = super::super::feed::render_rows(rows.iter(), NOW);
    let row = row_of(&body, 0);
    assert_eq!(row.str_at("status"), Some("unknown"));
    assert_eq!(row.at(&["collection", "status"]).and_then(|s| s.str()), Some("not_collected"));
    assert_eq!(row.get("profile").and_then(|p| p.i64()), Some(1));
    for key in ["utilization_5h", "utilization_7d", "credits", "stored_resets", "collected_at", "next_read_at", "account_id"] {
        assert_eq!(row.get(key), Some(&Value::Null), "{key}");
    }
}

/// A refusal is a used-up day window of the models it names, read at
/// the refusal; its reset is gemini's word or null, and the row is
/// `rejected` from then on.  Other accounts stay `unknown`.
#[test]
fn a_refusal_is_written_with_its_time_and_only_a_reset_gemini_gave() {
    let dir = home_with(&[1, 2, 3]);
    let heard = Heard {
        refusals: vec![
            refused(1, Scope::Model("gemini-2.5-pro".into()), NOW - 600, None),
            refused(2, Scope::Pro, NOW - 60, Some(NOW + 3_600)),
        ],
        answers: Vec::new(),
    };
    let rows = with_refusals(accounts(dir.path(), NOW), &[], &heard, NOW);
    let body = super::super::feed::render_rows(rows.iter(), NOW);
    let iso = super::super::feed::iso_utc;
    // (row, status, collected_at, [(label, reset, as_of)])
    let table: [(usize, &str, Option<i64>, Vec<(&str, Option<i64>, i64)>); 3] = [
        (0, "rejected", Some(NOW - 600), vec![("gemini-2.5-pro", None, NOW - 600)]),
        (1, "rejected", Some(NOW - 60), vec![("pro models", Some(NOW + 3_600), NOW - 60)]),
        (2, "unknown", None, Vec::new()),
    ];
    for (i, status, collected, models) in table {
        let row = row_of(&body, i);
        assert_eq!(row.str_at("status"), Some(status), "row {i}: {body}");
        assert_eq!(row.str_at("collected_at"), collected.map(iso).as_deref(), "row {i}");
        let got: Vec<(String, Option<i64>, String, Option<i64>, f64)> = row
            .get("model_limits")
            .unwrap()
            .arr()
            .iter()
            .map(|m| {
                let util = match m.get("utilization") {
                    Some(Value::Num(n)) => *n,
                    other => panic!("utilization {other:?}"),
                };
                (m.str_at("label").unwrap().to_string(), m.get("reset").and_then(Value::i64), m.str_at("as_of").unwrap().to_string(), m.get("window_minutes").and_then(Value::i64), util)
            })
            .collect();
        let want: Vec<(String, Option<i64>, String, Option<i64>, f64)> = models.iter().map(|(l, r, at)| (l.to_string(), *r, iso(*at), Some(1_440), 1.0)).collect();
        assert_eq!(got, want, "row {i}");
        if models.iter().any(|(_, r, _)| r.is_none()) {
            assert_eq!(row.get("model_limits").unwrap().arr()[0].get("reset"), Some(&Value::Null), "an unknown reset is null");
        }
    }
}

/// The refusal outlives the pass that wrote it and a restart (the
/// feed is read back), until it is over: its reset passed, a day passed
/// without one, a newer refusal of the same models, or an answer on a
/// model it covers after it.
#[test]
fn a_refusal_stands_until_its_reset_a_newer_refusal_or_an_answer() {
    let dir = home_with(&[1]);
    let pro = Scope::Model("gemini-2.5-pro".into());
    let first = Heard { refusals: vec![refused(1, pro.clone(), NOW, None)], answers: Vec::new() };
    let written = with_refusals(accounts(dir.path(), NOW), &[], &first, NOW);
    let body = super::super::feed::render_rows(written.iter(), NOW);
    let held = super::super::feed_load::load(&body);
    let pass = |heard: &Heard, now: i64| with_refusals(accounts(dir.path(), now), &held, heard, now);
    let shown = |rows: Vec<Account>| rows[0].models.iter().map(|m| (m.window.seen, m.window.reset)).collect::<Vec<_>>();

    let none = Heard::default();
    assert_eq!(shown(pass(&none, NOW + 300)), [(NOW, None)], "the next pass, after a restart, with nothing heard");
    assert_eq!(pass(&none, NOW + 300)[0].status(), "rejected");
    assert!(shown(pass(&none, NOW + DAY_S)).is_empty(), "no reset given: a day at most");
    assert_eq!(pass(&none, NOW + DAY_S)[0].status(), "unknown", "nothing stands: nothing known");

    let newer = Heard { refusals: vec![refused(1, pro.clone(), NOW + 600, Some(NOW + 7_200))], answers: Vec::new() };
    assert_eq!(shown(pass(&newer, NOW + 900)), [(NOW + 600, Some(NOW + 7_200))], "a newer refusal replaces it");
    let older = Heard { refusals: vec![refused(1, pro.clone(), NOW - 600, Some(NOW + 60))], answers: Vec::new() };
    assert_eq!(shown(pass(&older, NOW + 300)), [(NOW, None)], "an older one does not");
    let rows = with_refusals(accounts(dir.path(), NOW + 900), &pass(&newer, NOW + 900), &none, NOW + 7_200);
    assert!(rows[0].models.is_empty(), "its stated reset passed");

    let answered = |model: &str, at: i64| Heard { refusals: Vec::new(), answers: vec![(1, model.to_string(), at)] };
    assert!(shown(pass(&answered("gemini-2.5-pro", NOW + 60), NOW + 300)).is_empty(), "the account answered on it since");
    assert_eq!(shown(pass(&answered("gemini-2.5-pro", NOW - 60), NOW + 300)).len(), 1, "an answer before it");
    assert_eq!(shown(pass(&answered("gemini-2.5-flash", NOW + 60), NOW + 300)).len(), 1, "an answer on another model");
    let elsewhere = Heard { refusals: Vec::new(), answers: vec![(2, "gemini-2.5-pro".into(), NOW + 60)] };
    assert_eq!(shown(pass(&elsewhere, NOW + 300)).len(), 1, "another account's answer");
}

/// What the plugin hears is kept per account and models, newest first
/// in time, and bounded.
#[test]
fn heard_keeps_the_latest_per_account_and_is_bounded() {
    let mut h = Heard::default();
    h.refusal(refused(1, Scope::Any, NOW, None));
    h.refusal(refused(1, Scope::Any, NOW - 60, Some(NOW)));
    h.refusal(refused(1, Scope::Any, NOW, None));
    assert_eq!(h.refusals, [refused(1, Scope::Any, NOW, None)]);
    h.answer(1, "m", NOW);
    h.answer(1, "m", NOW - 5);
    assert_eq!(h.answers, [(1, "m".to_string(), NOW)]);
    for i in 0..2 * HEARD_CAP as i64 {
        h.refusal(refused(2, Scope::Model(format!("m{i}")), NOW + i, None));
        h.answer(2, &format!("m{i}"), NOW + i);
    }
    assert_eq!((h.refusals.len(), h.answers.len()), (HEARD_CAP, HEARD_CAP));
    assert!(h.refusals.iter().any(|r| r.at == NOW + 2 * HEARD_CAP as i64 - 1), "the newest is kept");
}
