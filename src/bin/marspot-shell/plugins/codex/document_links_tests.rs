use super::*;
use marspot_json::obj;

fn target(reader: impl BufRead, region: &Region) -> Option<String> {
    resolve(reader, region).path
}

fn message(role: &str, text: &str) -> String {
    let content = obj([("type", "output_text".into()), ("text", text.into())]);
    let payload = obj([
        ("type", "message".into()),
        ("role", role.into()),
        ("content", Value::Arr(vec![content])),
    ]);
    obj([("type", "response_item".into()), ("payload", payload)]).to_json() + "\n"
}

fn region(label: &str, prefix: &str, suffix: &str) -> Region {
    Region {
        label: label.into(),
        wrapped: Vec::new(),
        row_prefix: prefix.into(),
        row_suffix: suffix.into(),
    }
}

#[test]
fn document_link_resolves_only_an_unambiguous_assistant_markdown_target() {
    let label = "打开 Office 差量存储与审阅的离线 HTML";
    let path = "/tmp/office report.html";
    let user = message("user", &format!("[{label}](/wrong)"));
    let tool = message("tool", &format!("[{label}](/tool)"));
    let run = user
        + &tool
        + &message(
            "assistant",
            &format!(
                "\u{0060}[{label}](/code)\u{0060} [{label}](<{path}>) [{label}](file:///tmp/office%20report.html)"
            ),
        );
    assert_eq!(
        target(run.as_bytes(), &region(label, "", "")).as_deref(),
        Some(path)
    );
    let conflict = run + &message("assistant", &format!("[{label}](/different)"));
    assert_eq!(target(conflict.as_bytes(), &region(label, "", "")), None);
    assert_eq!(
        target(
            message("assistant", "[log](file://otherhost/tmp/a)").as_bytes(),
            &region("log", "", "")
        ),
        None
    );
}

#[test]
fn document_table_matches_visible_cells_and_keeps_conflicts_inert() {
    let table = "| Page | First | Second |\n| --- | --- | --- |\n| 登录页 | [查看截图](/tmp/first-login.png) | [查看截图](/tmp/second-login.png) |\n| 登录后首页 | [推送总览](/tmp/push.png) | [问题总览](/tmp/issue.png) |";
    let history = message("assistant", table);
    let clicks = [
        (
            region("查看截图", " 登录页      ", "    查看截图     "),
            "/tmp/first-login.png",
        ),
        (
            region("查看截图", " 登录页      查看截图    ", "    "),
            "/tmp/second-login.png",
        ),
        (
            region("推送总览", " 登录后首页   ", "    问题总览"),
            "/tmp/push.png",
        ),
        (
            region("问题总览", " 登录后首页   推送总览    ", "    "),
            "/tmp/issue.png",
        ),
    ];
    for (click, path) in clicks {
        assert_eq!(target(history.as_bytes(), &click).as_deref(), Some(path));
    }
    assert_eq!(
        target(history.as_bytes(), &region("查看截图", "", "")),
        None
    );
    let changed = history + &message("assistant", &table.replace("first-login", "other-login"));
    assert_eq!(
        target(
            changed.as_bytes(),
            &region("查看截图", "登录页", "查看截图")
        ),
        None
    );
    assert_eq!(
        target(
            changed.as_bytes(),
            &region("查看截图", "登录页 查看截图", "")
        )
        .as_deref(),
        Some("/tmp/second-login.png")
    );
}

#[test]
fn independent_links_across_a_row_break_cannot_open_a_third_target() {
    let history = message("assistant", "[Before](/tmp/one)\n\n[After](/tmp/two)");
    let mut click = region("After", "", "");
    click.wrapped = vec!["Before".into(), "After".into()];
    assert_eq!(
        target(history.as_bytes(), &click).as_deref(),
        Some("/tmp/two")
    );
    let ambiguous = history + &message("assistant", "[BeforeAfter](/tmp/three)");
    assert_eq!(target(ambiguous.as_bytes(), &click), None);

    let actual_wrap = message("assistant", "[Before After](/tmp/wrapped)");
    assert_eq!(
        target(actual_wrap.as_bytes(), &click).as_deref(),
        Some("/tmp/wrapped")
    );
}

#[test]
fn a_prose_target_cannot_be_shadowed_by_a_visually_equal_table_row() {
    let history = message(
        "assistant",
        "| A | B | C |\n| --- | --- | --- |\n| Left | [Label](/tmp/table) | Right |",
    );
    let history = history + &message("assistant", "Left    [Label](/tmp/prose)    Right");
    assert_eq!(
        target(history.as_bytes(), &region("Label", "Left", "Right")),
        None
    );
}

// records copied from a codex 0.177.3 rollout, with account ids, the
// instructions and the repository url shortened
const SESSION_META: &str = r#"{"timestamp":"2026-12-12T07:27:14.146Z","ordinal":0,"type":"session_meta","payload":{"account_scoped":true,"creator_user_id":"user-0","creator_account_id":"00000000-0000-0000-0000-000000000000","session_id":"01a26925-efd5-7660-a349-9246437717cd","id":"01a26925-efd5-7660-a349-9246437717cd","timestamp":"2026-12-12T07:27:03.653Z","cwd":"$CWD","runtime_workspace_roots":["$CWD"],"originator":"codex-tui","cli_version":"0.177.3","source":"vscode","thread_source":"user","model_provider":"openai","base_instructions":{"text":"You are Codex."},"history_mode":"paginated","context_window":{"window_id":"01a26925-efd6-71a2-b939-02a796f2c449"},"git":{"commit_hash":"a13dba49db1df197e39df8602d8e1ce80590c8ea","branch":"develop","repository_url":"git@example.com:org/repo.git"}}}"#;
const TURN_CONTEXT: &str = r#"{"timestamp":"2026-12-12T08:00:12.040Z","ordinal":62,"type":"turn_context","payload":{"turn_id":"01a26944-46f5-7521-a56f-c251567513a2","root_turn_id":"01a26944-46f5-7521-a56f-c251567513a2","disabled_plugin_ids":[],"cwd":"$CWD","approval_policy":"never","approvals_reviewer":"user","permission_profile":{"type":"disabled"},"model":"gpt-6.3-astra","comp_hash":"3000","multi_agent_version":"v2","realtime_active":false,"cyber_access_program":"standard","effort":"medium","summary":"none","sandbox_policy":{"type":"danger-full-access"}}}"#;

fn context(kind: &str, cwd: &str) -> String {
    let line = if kind == "session_meta" {
        SESSION_META
    } else {
        TURN_CONTEXT
    };
    line.replace("$CWD", cwd) + "\n"
}

// the reply a codex pane showed, with the label in the middle of a
// paragraph and its destination relative to the conversation's cwd
const REPLY: &str = "**VIS 的现状验收已经做完，正式修订还没开始。**\n\n远端实测结果如下。\n\n| 检查项目 | 结果 |\n|---|---|\n| Python 测试 | 20 项通过 |\n| 应用样张 | 72 件通过 |\n| 视觉回归 | 40 张图存在渲染差异 |\n\n视觉回归已经确认新旧 SVG 源文件完全一致，临时对照构建也成功生成了完整 ZIP，正式基准没有改动。\n\n接下来需要修订英文文案、日文文书、界面语言、Golia Lab 字标规范，以及构建的可复现性。\n\n项目的 `rfc-workflow.md` 要求较大改动先确认方案。我已写好[实施方案](.dev/rfcs/20261212-vis.md)，正在等你确认。你回复「按方案做」即可，具体设计取舍我来负责。\n\n两台远端 runner 的副本均已清理。仓库原有遗留项未改动。";

#[test]
fn a_relative_destination_resolves_against_the_conversation_cwd() {
    let click = region(
        "实施方案",
        "  项目的 rfc-workflow.md 要求较大改动先确认方案。我已写好",
        "，正在",
    );
    let earlier = message("assistant", "[日文品牌手册](vis/brand-dist/index-ja.html)");
    let history = context("session_meta", "/work/goliajp")
        + &earlier
        + &context("turn_context", "/work/goliajp")
        + &message("assistant", REPLY)
        + &message("user", "另外你说的实施方案主要是干什么");
    let resolved = resolve(history.as_bytes(), &click);
    assert_eq!(
        resolved.path.as_deref(),
        Some("/work/goliajp/.dev/rfcs/20261212-vis.md")
    );
    assert_eq!(resolved.outcome(), "hit");

    // without a cwd the relative destination cannot be placed
    let no_cwd = message("assistant", REPLY);
    let resolved = resolve(no_cwd.as_bytes(), &click);
    assert_eq!(resolved.path, None);
    assert_eq!(resolved.outcome(), "ambiguous_or_not_a_local_file");

    // each reply is resolved against the cwd its turn ran in
    let moved = history + &context("turn_context", "/elsewhere") + &message("assistant", REPLY);
    assert_eq!(target(moved.as_bytes(), &click), None);
}

#[test]
fn only_a_destination_without_a_scheme_is_relative() {
    let cwd = Some("/work");
    assert_eq!(
        local_file("docs/a b.md", cwd).as_deref(),
        Some("/work/docs/a b.md")
    );
    assert_eq!(
        local_file("src/x.rs:12", cwd).as_deref(),
        Some("/work/src/x.rs:12")
    );
    assert_eq!(
        local_file("docs/my%20report.md", cwd).as_deref(),
        Some("/work/docs/my report.md")
    );
    // `~` is not joined to the cwd: it stays inert like a scheme
    let inert = [
        "https://example.com/a",
        "mailto:a@b.c",
        "#top",
        "?q",
        "",
        "vscode:x",
        "a\nb",
        "a%0Ab",
    ];
    for dest in inert.into_iter().chain(["~/notes.md", "~", "~user/a.md"]) {
        assert_eq!(local_file(dest, cwd), None, "{dest:?}");
    }
    assert_eq!(local_file("docs/a.md", None), None);
    assert_eq!(local_file("/abs/a.md", None).as_deref(), Some("/abs/a.md"));
}

/// A right click opens its menu only with the answer, so a request the
/// shell cannot look up is still answered, with no target.
#[test]
fn document_link_a_request_for_a_pane_with_no_conversation_is_answered_with_no_target() {
    let sid = 0xD0C_0000_0001_u64;
    assert!(!peerbus::threads().contains_key(&sid));
    let ask = |label: &str| {
        obj([("id", Value::from(7_i64)), ("sid", Value::from(sid as i64)), ("label", Value::from(label))]).to_json()
    };
    for wire in [ask("实施方案"), ask("")] {
        request(&wire);
        let reply = marspot_json::parse(&take_reply().expect("an answer")).unwrap();
        assert_eq!(reply.get("id").and_then(Value::i64), Some(7), "{wire}");
        assert!(reply.str_at("path").is_none(), "{wire}");
    }
    request("not json");
    assert!(take_reply().is_none(), "nothing names the request to answer");
}

/// An answer waits for the supervisor next to the others: a slower
/// earlier lookup does not overwrite the answer to a later request.
#[test]
fn document_link_answers_to_different_requests_are_all_sent_and_held_within_a_bound() {
    let ids = |replies: Vec<String>| -> Vec<i64> {
        replies.iter().map(|r| marspot_json::parse(r).unwrap().get("id").and_then(Value::i64).unwrap()).collect()
    };
    let drain = || std::iter::from_fn(take_reply).collect::<Vec<_>>();
    let found = |id: i64, path: &str| Reply { sid: 1, id, view: None, path: Some(path.into()) };
    answer(found(2, "/later.md"));
    answer(found(1, "/earlier.md"));
    let replies = drain();
    assert_eq!(ids(replies.clone()), [2, 1], "both, in the order answered");
    assert!(replies[0].contains("/later.md") && replies[1].contains("/earlier.md"));

    // a second answer to the same id replaces the first
    no_target(3, 3);
    answer(found(3, "/a.md"));
    let replies = drain();
    assert_eq!(ids(replies.clone()), [3]);
    assert!(replies[0].contains("/a.md"));

    // unsent answers are held up to a bound, the oldest dropped first
    for id in 0..40 {
        no_target(1, id);
    }
    assert_eq!(ids(drain()), (24..40).collect::<Vec<_>>());
}
