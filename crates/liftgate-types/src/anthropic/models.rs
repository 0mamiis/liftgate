//! What each Claude model accepts on the Messages API: how it thinks, how thinking turns off,
//! which `output_config.effort` levels it takes and whether it allows a forced `tool_choice`.
//!
//! Read from the model id alone, so the names Anthropic-compatible endpoints use
//! (`claude-opus-5.5-high`, `claude-opus-4-5-20251101-thinking`, `anthropic.claude-…-v1:0`)
//! resolve like the official ones. An id this table does not know gets the newest models'
//! traits, which only take adaptive thinking.

use crate::canonical::ReasoningEffort;

/// How a model takes the `thinking` field when thinking is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaudeThinkingMode {
    /// `{type: "enabled", budget_tokens}` only (Claude 4.5 and older). `adaptive` is a 400.
    Extended,
    /// `{type: "adaptive"}`, depth set by `output_config.effort` (Claude 4.6 and newer).
    /// From Claude 4.7, `enabled` is a 400.
    Adaptive,
}

/// How a model's thinking turns off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaudeThinkingOff {
    /// `{type: "disabled"}` at any effort.
    Disabled,
    /// `{type: "disabled"}` at effort `high` or below (Opus 5, Haiku 5.5).
    DisabledUpToHigh,
    /// `{type: "between_tools"}` at effort `high` or below (Sonnet 5.5).
    BetweenToolsUpToHigh,
    /// Never: both `disabled` and `between_tools` are a 400 (Opus 5.5, Fable, Mythos).
    Never,
}

/// The Messages API traits of one Claude model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent per-model API capabilities taken from Anthropic's model tables"
)]
pub struct ClaudeModelTraits {
    pub thinking: ClaudeThinkingMode,
    pub thinking_off: ClaudeThinkingOff,
    /// Thinks without a `thinking` field (Claude 5 and newer, Mythos Preview).
    pub thinks_by_default: bool,
    /// Takes `output_config.effort`.
    pub effort: bool,
    /// Takes effort `xhigh`.
    pub xhigh: bool,
    /// Takes effort `max`.
    pub max: bool,
    /// Takes `tool_choice` `any` / `tool`; otherwise only `auto` and `none`.
    pub forced_tool_choice: bool,
}

impl ClaudeModelTraits {
    /// The `output_config.effort` value for `effort`: `xhigh` falls back to `max` and then to
    /// `high` on models without it. `None` on models that take no effort.
    #[must_use]
    pub const fn effort_value(self, effort: ReasoningEffort) -> Option<&'static str> {
        if !self.effort {
            return None;
        }
        Some(match effort {
            ReasoningEffort::Low => "low",
            ReasoningEffort::Medium => "medium",
            ReasoningEffort::High => "high",
            ReasoningEffort::XHigh if self.xhigh => "xhigh",
            ReasoningEffort::XHigh if self.max => "max",
            ReasoningEffort::XHigh => "high",
        })
    }
}

const fn traits(
    thinking: ClaudeThinkingMode,
    thinking_off: ClaudeThinkingOff,
    thinks_by_default: bool,
    efforts: (bool, bool, bool),
    forced_tool_choice: bool,
) -> ClaudeModelTraits {
    ClaudeModelTraits {
        thinking,
        thinking_off,
        thinks_by_default,
        effort: efforts.0,
        xhigh: efforts.1,
        max: efforts.2,
        forced_tool_choice,
    }
}

use ClaudeThinkingMode::{Adaptive, Extended};
use ClaudeThinkingOff::{BetweenToolsUpToHigh, Disabled, DisabledUpToHigh, Never};

const NO_EFFORT: (bool, bool, bool) = (false, false, false);
const UP_TO_HIGH: (bool, bool, bool) = (true, false, false);
const UP_TO_MAX: (bool, bool, bool) = (true, false, true);
const EVERY_EFFORT: (bool, bool, bool) = (true, true, true);

/// Claude 4.5 and older except Opus 4.5.
const LEGACY: ClaudeModelTraits = traits(Extended, Disabled, false, NO_EFFORT, true);
const OPUS_4_5: ClaudeModelTraits = traits(Extended, Disabled, false, UP_TO_HIGH, true);
/// Opus 4.6 and Sonnet 4.6 (extended thinking still works there but is deprecated).
const CLAUDE_4_6: ClaudeModelTraits = traits(Adaptive, Disabled, false, UP_TO_MAX, true);
/// Opus 4.7 and 4.8.
const OPUS_4_7: ClaudeModelTraits = traits(Adaptive, Disabled, false, EVERY_EFFORT, true);
const OPUS_5: ClaudeModelTraits = traits(Adaptive, DisabledUpToHigh, true, EVERY_EFFORT, true);
const SONNET_5: ClaudeModelTraits = traits(Adaptive, Disabled, true, EVERY_EFFORT, true);
const HAIKU_5_5: ClaudeModelTraits = traits(Adaptive, DisabledUpToHigh, true, EVERY_EFFORT, true);
const SONNET_5_5: ClaudeModelTraits =
    traits(Adaptive, BetweenToolsUpToHigh, true, EVERY_EFFORT, false);
const OPUS_5_5: ClaudeModelTraits = traits(Adaptive, Never, true, EVERY_EFFORT, false);
/// Fable 5 and Mythos 5.
const FABLE_5: ClaudeModelTraits = traits(Adaptive, Never, true, EVERY_EFFORT, true);
/// Fable and Mythos 5.1 and newer.
const FABLE_5_1: ClaudeModelTraits = traits(Adaptive, Never, true, EVERY_EFFORT, false);
const MYTHOS_PREVIEW: ClaudeModelTraits = traits(Adaptive, Never, true, UP_TO_MAX, true);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    Opus,
    Sonnet,
    Haiku,
    Fable,
    Mythos,
}

impl Family {
    fn of(token: &str) -> Option<Self> {
        match token {
            "opus" => Some(Self::Opus),
            "sonnet" => Some(Self::Sonnet),
            "haiku" => Some(Self::Haiku),
            "fable" => Some(Self::Fable),
            "mythos" => Some(Self::Mythos),
            _ => None,
        }
    }
}

/// The traits of the Claude model `model` names.
#[must_use]
pub fn claude_model_traits(model: &str) -> ClaudeModelTraits {
    let Some((family, version)) = parse_claude_model(model) else {
        return OPUS_5_5;
    };
    match (family, version) {
        (Family::Opus, Some(v)) if v >= (5, 5) => OPUS_5_5,
        (Family::Opus, Some(v)) if v >= (5, 0) => OPUS_5,
        (Family::Opus, Some(v)) if v >= (4, 7) => OPUS_4_7,
        (Family::Opus, Some((4, 6))) | (Family::Sonnet, Some((4, 6..=9))) => CLAUDE_4_6,
        (Family::Opus, Some((4, 5))) => OPUS_4_5,
        (Family::Opus | Family::Sonnet | Family::Haiku, Some(v)) if v < (4, 6) => LEGACY,
        (Family::Sonnet, Some(v)) if v < (5, 5) => SONNET_5,
        (Family::Sonnet, _) => SONNET_5_5,
        (Family::Haiku, _) => HAIKU_5_5,
        (Family::Mythos, None) => MYTHOS_PREVIEW,
        (Family::Fable | Family::Mythos, Some((5, 0))) => FABLE_5,
        (Family::Fable | Family::Mythos, _) => FABLE_5_1,
        (Family::Opus, _) => OPUS_5_5,
    }
}

/// The family and `(major, minor)` version of a Claude model id; the version is `None` when
/// the id carries none (`claude-mythos-preview`). Dates, effort and `thinking` suffixes, and
/// vendor prefixes and suffixes are ignored.
fn parse_claude_model(model: &str) -> Option<(Family, Option<(u8, u8)>)> {
    let lower = model.trim().to_ascii_lowercase();
    let start = lower.find("claude")?;
    let rest = lower.get(start + "claude".len()..)?;
    let tokens: Vec<&str> = rest
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    let (at, family) = tokens
        .iter()
        .enumerate()
        .find_map(|(i, t)| Family::of(t).map(|f| (i, f)))?;
    // `claude-opus-4-5-…` names the version after the family, `claude-3-5-sonnet-…` before it.
    let numbers = if at == 0 {
        tokens.get(1..).unwrap_or_default()
    } else {
        tokens.get(..at).unwrap_or_default()
    };
    let mut parts = numbers
        .iter()
        .map_while(|t| (t.len() <= 2).then(|| t.parse::<u8>().ok()).flatten());
    let version = parts.next().map(|major| (major, parts.next().unwrap_or(0)));
    Some((family, version))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_official_and_compatible_ids() {
        for (id, family, version) in [
            ("claude-opus-5-5", Family::Opus, Some((5, 5))),
            ("claude-opus-5.5-thinking-high", Family::Opus, Some((5, 5))),
            ("claude-opus-4-5-20251101", Family::Opus, Some((4, 5))),
            ("claude-opus-4-20250514", Family::Opus, Some((4, 0))),
            (
                "claude-haiku-4-5-20251001-thinking",
                Family::Haiku,
                Some((4, 5)),
            ),
            ("claude-3-7-sonnet-20250219", Family::Sonnet, Some((3, 7))),
            (
                "anthropic.claude-sonnet-4-6-v1:0",
                Family::Sonnet,
                Some((4, 6)),
            ),
            ("claude-fable-5", Family::Fable, Some((5, 0))),
            ("claude-mythos-preview", Family::Mythos, None),
        ] {
            assert_eq!(parse_claude_model(id), Some((family, version)), "{id}");
        }
        assert_eq!(parse_claude_model("gpt-6.2-astra"), None);
        assert_eq!(parse_claude_model("auto"), None);
    }

    #[test]
    fn traits_follow_the_per_model_tables() {
        let opus = claude_model_traits("claude-opus-5-5");
        assert_eq!(opus.thinking, Adaptive);
        assert_eq!(opus.thinking_off, Never);
        assert!(!opus.forced_tool_choice);
        assert_eq!(opus.effort_value(ReasoningEffort::XHigh), Some("xhigh"));

        assert_eq!(claude_model_traits("claude-fable-5-2"), FABLE_5_1);
        assert_eq!(claude_model_traits("claude-fable-5"), FABLE_5);
        assert_eq!(
            claude_model_traits("claude-sonnet-5-5").thinking_off,
            BetweenToolsUpToHigh
        );
        assert_eq!(
            claude_model_traits("claude-haiku-5-5").thinking_off,
            DisabledUpToHigh
        );
        assert_eq!(claude_model_traits("claude-opus-4-8"), OPUS_4_7);

        let opus_4_6 = claude_model_traits("claude-opus-4-6");
        assert_eq!(opus_4_6.thinking, Adaptive);
        assert!(!opus_4_6.thinks_by_default);
        assert_eq!(opus_4_6.effort_value(ReasoningEffort::XHigh), Some("max"));

        let opus_4_5 = claude_model_traits("claude-opus-4-5-20251101");
        assert_eq!(opus_4_5.thinking, Extended);
        assert_eq!(opus_4_5.effort_value(ReasoningEffort::XHigh), Some("high"));

        let haiku_4_5 = claude_model_traits("claude-haiku-4-5");
        assert_eq!(haiku_4_5.thinking, Extended);
        assert_eq!(haiku_4_5.effort_value(ReasoningEffort::High), None);
        assert_eq!(claude_model_traits("claude-sonnet-4-5-20250929"), LEGACY);

        assert_eq!(claude_model_traits("claude-mythos-preview"), MYTHOS_PREVIEW);
        assert_eq!(claude_model_traits("auto"), OPUS_5_5);
    }
}
