//! A refusal one pane meets is a fact about its account: the other
//! panes there on the same model leave too, and none is sent there.

use super::*;

/// After the feed's last measurement.
const AFTER: i64 = 1_794_073_148;
/// Before it.
const BEFORE: i64 = 1_790_000_000;

/// P1 one step from full by the feed, P2 with room, both measured the
/// day before. P1's week renews a week earlier, so with nothing else known it is where a resting pane goes.
fn feed(home: &std::path::Path, tag: &str) {
    fs::write(
        usage_feed(home),
        format!(
            r#"{{"generated_at": "2026-11-06T00:00:00+00:00", "accounts": [
               {{"name":"A","email":"{tag}1@example","status":"allowed","utilization_5h":null,
                "utilization_7d":0.99,"reset_5h":null,"reset_7d":4102444800,"tier":"default_claude_max_20x",
                "collected_at":"2026-11-06T00:00:00+00:00"}},
               {{"name":"B","email":"{tag}2@example","status":"allowed","utilization_5h":null,
                "utilization_7d":0.2,"reset_5h":null,"reset_7d":4103049600,"tier":"default_claude_max_20x",
                "collected_at":"2026-11-06T00:00:00+00:00"}}]}}"#
        ),
    )
    .unwrap();
}

fn rebalance(mode: marspot::settings::Rebalance) {
    marspot::settings::set_for_test(marspot::settings::Settings { cc_rebalance: mode, ..Default::default() });
}

fn confirmed(uuid: &str) {
    fs::write(model_push_dir().join(uuid), "opus-5-5\n/t/x.jsonl\nmedium\npids=1\nid=claude-opus-5-5\n").unwrap();
}

fn refused(home: &std::path::Path, uuid: &str, at: i64, model: &str) -> BindMeta {
    let mut m = pane_on_p1(home, uuid);
    m.refused_at = Some(quota::Refusal { at, model: model.into(), logged_out: false, window: quota::Window::Week });
    m
}

/// Pane 95 on P1 has been refused; pane 96 on P1 is resting and has
/// sent nothing.
fn two_on_p1(tag: &str, at: i64, model: &str) -> (TestHome, FakeHost, ClaudecodePlugin, ScanResult) {
    let home = quota_home(tag);
    feed(&home, tag);
    let host = FakeHost::new(home.join("state"));
    confirmed("u-95");
    confirmed("u-96");
    let mut plugin = stranded_plugin(refused(&home, "u-95", at, model), 95);
    plugin.last_meta.insert(96, pane_on_p1(&home, "u-96"));
    let mut result = scan_of(95, CcActivity::AwaitingUser);
    result.sessions_seen.push(96);
    result.new_activity.insert(96, CcActivity::AwaitingUser);
    result.new_vetoes.insert(96, (false, false));
    result.new_models.insert(96, "opus-5-5".into());
    (home, host, plugin, result)
}

fn moved(host: &FakeHost, sid: u64) -> Vec<String> {
    host.sent.lock().unwrap().iter().filter(|(s, _)| *s == sid).map(|(_, l)| l.clone()).collect()
}

#[test]
fn a_resting_pane_leaves_an_account_another_pane_was_refused_by() {
    rebalance(marspot::settings::Rebalance::Off);
    let (_home, host, mut plugin, mut result) = two_on_p1("rf", AFTER, "");
    sweep_after_notice(&mut plugin, &host, &mut result);
    sweep_after_notice(&mut plugin, &host, &mut result);
    let to = moved(&host, 96);
    assert_eq!(to.len(), 1, "the resting pane moves without being spoken to: {to:?}");
    assert!(to[0].contains(".claude-profile-2"), "{to:?}");
    assert_eq!(moved(&host, 95).len(), 1, "and so does the one refused");
}

#[test]
fn a_refusal_older_than_the_feed_moves_nobody() {
    rebalance(marspot::settings::Rebalance::Off);
    let (_home, host, mut plugin, mut result) = two_on_p1("ro", BEFORE, "");
    sweep_after_notice(&mut plugin, &host, &mut result);
    assert!(host.sent.lock().unwrap().is_empty(), "the feed measured after it and is believed");
}

#[test]
fn a_refusal_naming_another_model_leaves_this_one_alone() {
    rebalance(marspot::settings::Rebalance::Off);
    let (_home, host, mut plugin, mut result) = two_on_p1("rm", AFTER, "fable");
    sweep_after_notice(&mut plugin, &host, &mut result);
    assert!(moved(&host, 96).is_empty(), "a Fable cap says nothing about Opus");
}

#[test]
fn an_account_that_refused_a_pane_is_no_destination() {
    let room = |util_7d: f64, reset_7d: i64| quota::Room::Known {
        status: "allowed".into(),
        util_5h: None,
        util_7d: Some(util_7d),
        reset_7d,
        models: Vec::new(),
        models_measured_at: 1_793_836_800,
        measured_at: 1_793_836_800,
    };
    let feed = vec![(1u8, room(0.9, 4102444800)), (2u8, room(0.2, 4103049600))];
    // the allocation's view, which reads both accounts open
    let account = |profile: u8, week_used: f64, renews: i64| super::super::allocation_inputs::AccountIn {
        profile,
        week_used,
        fable_used: None,
        fable_known: true,
        week_renews: renews,
        fable_renews: renews,
        open: true,
        measured_at: 1_793_836_800,
        supply: Vec::new(),
        five: None,
    };
    let pane = super::super::allocation_inputs::PaneIn {
        sid: 1,
        profile: 2,
        number: 2,
        class: crate::plugins::allocation::Class::Plain,
        marked_at: None,
        refused_at: None,
        resting: true,
        helper: false,
        out: true,
        transcript: None,
        session: None,
        cwd: None,
    };
    let snap = super::super::allocation_inputs::Snapshot {
        now: 1_793_836_800,
        feed_at: Some(1_793_836_800),
        accounts: vec![account(1, 0.9, 4102444800), account(2, 0.2, 4103049600)],
        panes: vec![pane],
        live: vec![1],
        refused_five: Vec::new(),
    };
    let view = super::super::allocation_view::View::of_defaults(&snap);
    let target = |seen: &mut seen::Seen| {
        let mut rooms = feed.clone();
        seen.mark(&mut rooms, &[], AFTER);
        match view.must_move(&rooms, 1, 2, crate::plugins::allocation::Class::Plain).0 {
            quota::Move::To(t) => Some(t),
            quota::Move::Hold(_) => None,
        }
    };

    // with nothing known against it, P1 is where a pane leaving P2 goes
    let mut seen = seen::Seen::default();
    assert_eq!(target(&mut seen), Some(1));

    // a Fable cap spent there says nothing about Opus
    seen.out.insert((1, "fable".into()), seen::Out::new(AFTER, quota::Window::Week));
    assert_eq!(target(&mut seen), Some(1));

    // once a pane there has been refused outright, it is no destination
    seen.out.insert((1, String::new()), seen::Out::new(AFTER, quota::Window::Week));
    assert_eq!(target(&mut seen), None);

    // until the feed measures it again, after the refusal
    seen.out.clear();
    seen.out.insert((1, String::new()), seen::Out::new(BEFORE, quota::Window::Week));
    assert_eq!(target(&mut seen), Some(1));
}

/// The record the CLI queues when a background agent stops, in the
/// shape it writes for an agent the API refused.
fn agent_notice(at: &str, status: &str, summary: &str) -> String {
    format!(
        r#"{{"type":"queue-operation","operation":"enqueue","timestamp":"{at}","sessionId":"0f0e0d0c","content":"<task-notification>\n<task-id>a0000000000000002</task-id>\n<tool-use-id>toolu_test2</tool-use-id>\n<output-file>/private/tmp/tasks/a000.output</output-file>\n<status>{status}</status>\n<summary>{summary}</summary>\n</task-notification>"}}"#
    )
}

const AGENT_REFUSED: &str = r#"Agent \"Fable: write the parser spec\" failed: Agent terminated early due to an API error: You've reached your Fable limit. Run /usage-credits to continue or switch models with /model. (error type rate_limit, HTTP 429, request id req_test2, model sent to the API: claude-fable-5-2)"#;

#[test]
fn an_agent_the_api_refused_is_read_from_the_notice_of_its_failure() {
    let failed = agent_notice("2026-11-11T11:17:55.829Z", "failed", AGENT_REFUSED);
    let r = last_agent_refusal(&failed).expect("a refused agent");
    assert_eq!(r.at, 1_794_395_875);
    assert!(quota::same_model(&r.model, "fable"), "{:?}", r.model);
    assert!(!quota::same_model(&r.model, "opus"), "{:?}", r.model);
    assert_eq!(last_quota_refusal(&failed), None, "the session itself was not refused");

    // a later agent that got an answer is the background work going on
    let done = agent_notice("2026-11-11T11:18:40.000Z", "completed", r#"Agent \"reviewer\" finished"#);
    assert_eq!(last_agent_refusal(&format!("{failed}\n{done}\n")), None);
    assert!(last_agent_refusal(&format!("{done}\n{failed}\n")).is_some(), "the newest report decides");

    // a background command ending says nothing about the account
    let command = agent_notice(
        "2026-11-11T11:18:41.000Z",
        "completed",
        r#"Background command \"make\" completed (exit code 0)"#,
    );
    assert!(last_agent_refusal(&format!("{failed}\n{command}\n")).is_some());

    // failing for another reason is not the account refusing
    let overloaded = agent_notice(
        "2026-11-11T11:19:00.000Z",
        "failed",
        r#"Agent \"x\" failed: Agent terminated early due to an API error: Overloaded (error type overloaded_error, HTTP 529, model sent to the API: claude-fable-5-2)"#,
    );
    assert_eq!(last_agent_refusal(&overloaded), None);

    // nor when the agent's last output, carried after the summary,
    // quotes a refusal it never got
    let quoting = overloaded.replace(
        r"</summary>\n",
        r"</summary>\n<result>it said: You've hit your Fable limit · resets Nov 27 at 2pm (model sent to the API: claude-fable-5-2)</result>\n",
    );
    assert!(quoting.contains("<result>"), "{quoting}");
    assert_eq!(last_agent_refusal(&quoting), None);
    assert_eq!(super::super::refusal::refused_agent_name(&quoting).as_deref(), Some("x"));

    // nor are the same words quoted in a message
    let quoted = format!(
        r#"{{"parentUuid":"p","isSidechain":false,"type":"user","message":{{"role":"user","content":{}}},"timestamp":"2026-11-11T11:20:00.000Z"}}"#,
        format_args!("\"{}\"", failed.replace('\\', "\\\\").replace('"', "\\\""))
    );
    assert_eq!(last_agent_refusal(&quoted), None);
}
