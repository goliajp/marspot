use super::{short_label, AgentKind, SHORT_LABEL_MAX};
use AgentKind::{Claude, Codex, Gemini, Kimi};

#[test]
fn every_model_has_one_short_label() {
    let table = [
        // claude: no agent name, no prefix, no date, no suffix, dotted version
        (Claude, "claude-opus-5-5", "opus5.5"),
        (Claude, "claude-fable-5-2", "fable5.2"),
        (Claude, "claude-fable-5-2[1m]", "fable5.2"),
        (Claude, "claude-sonnet-5-5", "sonnet5.5"),
        (Claude, "claude-haiku-5-5-20261001", "haiku5.5"),
        (Claude, "opus-5-5", "opus5.5"),
        (Claude, "Opus 5.5", "opus5.5"),
        (Claude, "Fable 5.2 (1M context)", "fable5.2"),
        (Claude, "claude-opus-5", "opus5"),
        // an alias nothing resolved stays the alias; default is the agent
        (Claude, "opus", "opus"),
        (Claude, "fable", "fable"),
        (Claude, "sonnet", "sonnet"),
        (Claude, "haiku", "haiku"),
        (Claude, "opus[1m]", "opus"),
        (Claude, "default", "claude"),
        (Claude, "Default (recommended)", "claude"),
        (Claude, "", "claude"),
        (Codex, "default", "codex"),
        (Gemini, "", "gemini"),
        (Kimi, "default", "kimi"),
        // gpt: version, then the first letter of each variant word
        (Codex, "gpt-6-astra", "gpt6a"),
        (Codex, "gpt-5.5-codex", "gpt5.5c"),
        (Codex, "gpt-5-codex-mini", "gpt5cm"),
        (Codex, "gpt-5.1-codex-max", "gpt5.1cx"),
        (Codex, "gpt-5-pro", "gpt5p"),
        (Codex, "gpt-5-nano", "gpt5n"),
        (Codex, "gpt-5.5-zephyr", "gpt5.5z"),
        (Codex, "gpt-5-2025-08-07", "gpt5"),
        (Codex, "o3", "o3"),
        (Codex, "o4-mini", "o4m"),
        // gemini
        (Gemini, "gemini-3-pro", "gem3p"),
        (Gemini, "models/gemini-3-pro", "gem3p"),
        (Gemini, "gemini-2.5-flash", "gem2.5f"),
        (Gemini, "gemini-2.5-flash-lite", "gem2.5fl"),
        // kimi
        (Kimi, "kimi-k2.5", "k2.5"),
        (Kimi, "k2.5", "k2.5"),
        (Kimi, "kimi-k2-thinking", "k2t"),
        (Kimi, "kimi-for-coding", "kimi"),
        (Kimi, "kimi-for-coding-highspeed", "kimih"),
    ];
    for (agent, id, want) in table {
        assert_eq!(short_label(agent, id), want, "{agent:?} {id:?}");
    }
}

#[test]
fn a_label_is_at_most_nine_characters() {
    assert_eq!(SHORT_LABEL_MAX, 9);
    assert_eq!(short_label(Claude, "claude-sonnet-5-5"), "sonnet5.5", "nine fits whole");
    // a known shape too long is cut like any other
    assert_eq!(short_label(Gemini, "gemini-2.5-flash-lite-preview-image"), "gem2.5fl\u{2026}");
    for id in ["claude-sonnet-5-5-thinking-extended", "llama-3.1-70b-instruct", "gpt-5.5-codex-mini-max-pro"] {
        let l = short_label(Codex, id);
        assert!(l.chars().count() <= SHORT_LABEL_MAX, "{id}: {l}");
    }
}

#[test]
fn an_unknown_model_is_cleaned_then_cut_with_an_ellipsis() {
    assert_eq!(short_label(Codex, "llama-3.1-70b-instruct"), "llama-3.\u{2026}");
    assert_eq!(short_label(Claude, "claude-mystery-model-20261001"), "mystery-\u{2026}");
    assert_eq!(short_label(Kimi, "kimi-latest"), "kimi-lat\u{2026}");
    // short enough: cleaned, kept whole
    assert_eq!(short_label(Codex, "Qwen3"), "qwen3");
    assert_eq!(short_label(Claude, "opusplan"), "opusplan");
}
