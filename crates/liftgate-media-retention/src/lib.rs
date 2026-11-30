//! Outbound multimodal retention.
//!
//! Harnesses resend the whole conversation on every turn, so screenshots and other attachments
//! accumulate until the request or the model's context overflows. When
//! [`OptimizationPolicy::media_retention`] is on, only the [`DEFAULT_RETAINED_MEDIA`] most recent
//! media parts are forwarded; each older one is replaced in place by a short text note.
//!
//! The transform is applied to the outbound copy of the history only. Messages, their order,
//! roles, tool calls and tool-result ids stay unchanged, so session prefix hashes and stored
//! `previous_response_id` history (computed from the unpruned request) are not affected.
//!
//! Every media kind is classified by [`media_kind`], whose exhaustive match makes a new
//! multimodal [`CanonicalPart`] variant (audio, documents, video) a compile error until it is
//! classified here.

#![forbid(unsafe_code)]

use std::borrow::Cow;

use liftgate_types::canonical::{CanonicalMessage, CanonicalPart};
use liftgate_types::provider::OptimizationPolicy;

/// Number of most recent media parts forwarded when retention is on.
pub const DEFAULT_RETAINED_MEDIA: usize = 10;

/// Kind of multimodal content part subject to retention.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MediaKind {
    Image,
}

impl MediaKind {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Image => "image",
        }
    }
}

/// Classifies `part` as media, or `None` for text, reasoning and tool parts.
#[must_use]
pub const fn media_kind(part: &CanonicalPart) -> Option<MediaKind> {
    match part {
        CanonicalPart::ImageBase64 { .. } => Some(MediaKind::Image),
        CanonicalPart::Text(_)
        | CanonicalPart::Reasoning(_)
        | CanonicalPart::SignedThinking { .. }
        | CanonicalPart::RedactedThinking { .. }
        | CanonicalPart::ToolCall { .. }
        | CanonicalPart::ToolResult { .. } => None,
    }
}

/// Outcome of one retention pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MediaRetentionReport {
    /// Media parts in the input.
    pub input: usize,
    /// Media parts replaced by a note.
    pub removed: usize,
    /// Payload bytes (media type plus encoded data) no longer forwarded.
    pub removed_bytes: usize,
}

impl MediaRetentionReport {
    #[must_use]
    pub const fn retained(&self) -> usize {
        self.input.saturating_sub(self.removed)
    }

    #[must_use]
    pub const fn changed(&self) -> bool {
        self.removed > 0
    }
}

/// Counts media parts across `messages`.
#[must_use]
pub fn count_media(messages: &[CanonicalMessage]) -> usize {
    messages
        .iter()
        .flat_map(|m| &m.parts)
        .filter(|p| media_kind(p).is_some())
        .count()
}

fn omitted_note(kind: MediaKind, keep: usize) -> CanonicalPart {
    CanonicalPart::Text(format!(
        "[Earlier {} omitted by the gateway: only the {keep} most recent attachments are forwarded.]",
        kind.label()
    ))
}

/// Applies `policy.media_retention` with the default limit.
#[must_use]
pub fn apply_policy<'a>(
    messages: Cow<'a, [CanonicalMessage]>,
    policy: &OptimizationPolicy,
) -> (Cow<'a, [CanonicalMessage]>, MediaRetentionReport) {
    if policy.media_retention {
        retain_recent_media(messages, DEFAULT_RETAINED_MEDIA)
    } else {
        (messages, MediaRetentionReport::default())
    }
}

/// Keeps the `keep` most recent media parts and replaces older ones with a text note.
///
/// Returns `messages` untouched (no copy) when it holds at most `keep` media parts.
#[must_use]
pub fn retain_recent_media(
    messages: Cow<'_, [CanonicalMessage]>,
    keep: usize,
) -> (Cow<'_, [CanonicalMessage]>, MediaRetentionReport) {
    let input = count_media(&messages);
    let mut remaining = input.saturating_sub(keep);
    let mut report = MediaRetentionReport {
        input,
        removed: remaining,
        removed_bytes: 0,
    };
    if remaining == 0 {
        return (messages, report);
    }
    let mut omit = |part: &CanonicalPart| -> Option<CanonicalPart> {
        let kind = media_kind(part)?;
        if remaining == 0 {
            return None;
        }
        remaining -= 1;
        report.removed_bytes = report
            .removed_bytes
            .saturating_add(part.estimated_heap_bytes());
        Some(omitted_note(kind, keep))
    };
    let out = match messages {
        Cow::Owned(mut owned) => {
            for part in owned.iter_mut().flat_map(|m| m.parts.iter_mut()) {
                if let Some(note) = omit(part) {
                    *part = note;
                }
            }
            owned
        }
        // Clone only what is forwarded: omitted media payloads are never copied.
        Cow::Borrowed(borrowed) => borrowed
            .iter()
            .map(|m| CanonicalMessage {
                role: m.role,
                parts: m
                    .parts
                    .iter()
                    .map(|p| omit(p).unwrap_or_else(|| p.clone()))
                    .collect(),
            })
            .collect(),
    };
    (Cow::Owned(out), report)
}

#[cfg(test)]
mod tests {
    use liftgate_types::canonical::CanonicalRole;

    use super::*;

    fn image(id: usize) -> CanonicalPart {
        CanonicalPart::ImageBase64 {
            media_type: "image/png".to_owned(),
            data: format!("image-{id}"),
        }
    }

    fn history(images: usize) -> Vec<CanonicalMessage> {
        let mut out = Vec::new();
        for id in 0..images {
            out.push(CanonicalMessage {
                role: CanonicalRole::Assistant,
                parts: vec![CanonicalPart::ToolCall {
                    call_id: format!("call-{id}"),
                    name: "screenshot".to_owned(),
                    arguments: "{}".to_owned(),
                    is_custom: false,
                }],
            });
            out.push(CanonicalMessage {
                role: CanonicalRole::User,
                parts: vec![
                    CanonicalPart::ToolResult {
                        call_id: format!("call-{id}"),
                        output: format!("shot {id}"),
                        is_error: false,
                    },
                    image(id),
                ],
            });
        }
        out
    }

    #[test]
    fn keeps_latest_media_and_preserves_structure() {
        let msgs = history(13);
        let (out, report) = retain_recent_media(Cow::Borrowed(&msgs), DEFAULT_RETAINED_MEDIA);
        assert_eq!(report.input, 13);
        assert_eq!(report.removed, 3);
        assert_eq!(report.retained(), 10);
        assert_eq!(
            report.removed_bytes,
            3 * ("image/png".len() + "image-0".len())
        );
        assert_eq!(out.len(), msgs.len());
        for (before, after) in msgs.iter().zip(out.iter()) {
            assert_eq!(before.role, after.role);
            assert_eq!(before.parts.len(), after.parts.len());
            assert_eq!(before.parts.first(), after.parts.first());
        }
        for id in 0..3 {
            let Some(CanonicalPart::Text(note)) = out.get(id * 2 + 1).and_then(|m| m.parts.get(1))
            else {
                panic!("image {id} should be replaced by a note");
            };
            assert!(note.contains("10 most recent"), "{note}");
        }
        assert_eq!(out.get(7).and_then(|m| m.parts.get(1)), Some(&image(3)));
        assert_eq!(count_media(&out), 10);
    }

    #[test]
    fn owned_and_borrowed_inputs_give_identical_output() {
        let msgs = history(12);
        let (borrowed, a) = retain_recent_media(Cow::Borrowed(&msgs), 4);
        let (owned, b) = retain_recent_media(Cow::Owned(msgs.clone()), 4);
        assert_eq!(a, b);
        assert_eq!(borrowed, owned);
    }

    #[test]
    fn under_limit_and_disabled_policy_borrow_without_copy() {
        let msgs = history(DEFAULT_RETAINED_MEDIA);
        let (out, report) = retain_recent_media(Cow::Borrowed(&msgs), DEFAULT_RETAINED_MEDIA);
        assert!(matches!(out, Cow::Borrowed(_)));
        assert!(!report.changed());

        let many = history(30);
        let off = OptimizationPolicy {
            media_retention: false,
            ..OptimizationPolicy::optimized()
        };
        let (out, report) = apply_policy(Cow::Borrowed(&many), &off);
        assert!(matches!(out, Cow::Borrowed(_)));
        assert_eq!(report, MediaRetentionReport::default());

        let (out, report) = apply_policy(Cow::Borrowed(&many), &OptimizationPolicy::optimized());
        assert_eq!(report.removed, 20);
        assert_eq!(count_media(&out), DEFAULT_RETAINED_MEDIA);
    }

    #[test]
    fn zero_keep_removes_every_media_part() {
        let msgs = history(3);
        let (out, report) = retain_recent_media(Cow::Borrowed(&msgs), 0);
        assert_eq!(report.removed, 3);
        assert_eq!(count_media(&out), 0);
    }
}
