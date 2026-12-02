use super::*;

/// Removes billing noise and terminal control sequences, reporting whether anything changed.
#[must_use]
pub fn readable_output(raw: &str) -> (String, bool) {
    let billing_clean = strip_billing_noise(raw);
    let term_clean = scrub_terminal_control_noise(&billing_clean);
    let changed = term_clean.len() != raw.len() || term_clean.as_ref() != raw;
    (term_clean.into_owned(), changed)
}

/// Compacts a verification error using only the caller's patch and output. Paths in those
/// strings name the caller's workspace and must never be opened on the gateway.
#[must_use]
pub fn diagnose_apply_patch_failure(text: &str, patch_arguments: Option<&str>) -> Option<String> {
    let failure = text
        .trim_start()
        .strip_prefix("apply_patch verification failed:")?
        .trim_start();
    let (header, body) = failure.split_once('\n').unwrap_or((failure, ""));
    let header = header.trim();
    let patch_text = patch_arguments.map(extract_patch_field);

    let mut out = if header.starts_with("Failed to find context '") {
        let mut msg = format!(
            "apply_patch verification failed: {} (atomic: no files were modified).\n",
            header.get(..header.floor_char_boundary(400))?
        );
        if let Some(after_pfx) = header.strip_prefix("Failed to find context '")
            && let Some((anchor, _)) = after_pfx.rsplit_once("' in ")
            && let Some(ref patch) = patch_text
        {
            let anchor_occurrences = patch
                .lines()
                .filter(|line| {
                    line.strip_prefix("@@ ")
                        .is_some_and(|rest| rest.trim() == anchor.trim())
                })
                .count();
            if anchor_occurrences > 1 {
                msg.push_str(&format!(
                    "  `@@ {}` appeared {anchor_occurrences} times; V4A searches monotonically forward from the previous hunk, so a second hunk with the same `@@ <header>` cannot match.\n",
                    anchor.get(..anchor.floor_char_boundary(120)).unwrap_or_default()
                ));
            } else {
                msg.push_str(
                    "  `@@ <header>` must match a line at or after the previous hunk's position; prefer bare `@@` with 1-3 exact context lines.\n",
                );
            }
        }
        msg
    } else {
        let path = header
            .strip_prefix("Failed to find expected lines in ")?
            .strip_suffix(':')?;
        let expected = body
            .split_once("\n[Hint:")
            .map_or(body, |(expected, _)| expected)
            .trim_end();
        let count = expected.lines().count();
        if count == 0 {
            return None;
        }
        let path = path.get(..path.floor_char_boundary(200))?;
        let hunk_loc = patch_text
            .as_deref()
            .and_then(|patch| locate_failed_hunk_in_patch(patch, expected))
            .map(|(file_hunk_idx, file_hunk_total, global_idx, global_total)| {
                if global_total > file_hunk_total {
                    format!(
                        "; failed at hunk {file_hunk_idx}/{file_hunk_total} of target (hunk {global_idx}/{global_total} overall)"
                    )
                } else {
                    format!("; failed at hunk {file_hunk_idx}/{file_hunk_total}")
                }
            })
            .unwrap_or_default();
        let mut out = format!(
            "apply_patch verification failed: Failed to find expected lines in {path} (atomic: no files were modified; expected hunk had {count} line(s){hunk_loc}).\n"
        );
        let mut append_lines = |lines: &mut dyn Iterator<Item = &str>| {
            for line in lines {
                out.push_str("  ");
                out.push_str(
                    line.get(..line.floor_char_boundary(200))
                        .unwrap_or_default(),
                );
                out.push('\n');
            }
        };
        if count <= 12 {
            append_lines(&mut expected.lines());
        } else {
            append_lines(&mut expected.lines().take(5));
            out.push_str(&format!(
                "  ... ({} expected line(s) omitted) ...\n",
                count - 10
            ));
            for line in expected.lines().skip(count - 5) {
                out.push_str("  ");
                out.push_str(
                    line.get(..line.floor_char_boundary(200))
                        .unwrap_or_default(),
                );
                out.push('\n');
            }
        }
        if count >= 35 {
            out.push_str(
                "Large monolithic hunk failed: do NOT regenerate a full-file diff; read the exact target slice (`mcp_lg_read_context_spill` if spilled) and use small `@@` hunks (1-3 context lines).\n",
            );
        }
        out
    };

    if let Some(ref patch) = patch_text {
        let mut targets = Vec::new();
        for path in patch.lines().filter_map(|line| {
            ["*** Update File: ", "*** Add File: ", "*** Delete File: "]
                .into_iter()
                .find_map(|prefix| line.strip_prefix(prefix))
                .map(str::trim)
        }) {
            if !path.is_empty() && !targets.contains(&path) {
                targets.push(path);
                if targets.len() == 6 {
                    break;
                }
            }
        }
        if targets.len() > 1 {
            out.push_str("Atomic multi-file rollback: no patch targets were modified (");
            for (index, path) in targets.iter().take(5).enumerate() {
                if index != 0 {
                    out.push_str(", ");
                }
                out.push_str(
                    path.get(..path.floor_char_boundary(140))
                        .unwrap_or_default(),
                );
            }
            if targets.len() == 6 {
                out.push_str(", …");
            }
            out.push_str(").\n");
        }
    }
    out.push_str("[Hint: Re-read the target in the caller's workspace and use a small V4A hunk with exact unchanged context. V4A searches from the previous hunk's position.]");
    Some(out)
}

/// Matches `expected_body` (from Codex's verification error) against hunks in `patch` without
/// touching the filesystem, returning `(1-based hunk in file, total hunks in file, 1-based global hunk, total global hunks)`.
fn locate_failed_hunk_in_patch(
    patch: &str,
    expected_body: &str,
) -> Option<(usize, usize, usize, usize)> {
    let expected_lines: Vec<&str> = expected_body.lines().collect();
    if expected_lines.is_empty() {
        return None;
    }
    let mut file_hunks: Vec<(usize, Vec<&str>)> = Vec::new();
    let mut cur_file_id = 0usize;
    let mut in_update = false;
    let mut cur_old: Option<Vec<&str>> = None;

    for line in patch.lines() {
        if line.starts_with("*** Update File: ") {
            if let Some(old) = cur_old.take() {
                file_hunks.push((cur_file_id, old));
            }
            cur_file_id += 1;
            in_update = true;
            continue;
        }
        if line.starts_with("*** ") {
            if line != "*** End of File" && !line.starts_with("*** Move to: ") {
                if let Some(old) = cur_old.take() {
                    file_hunks.push((cur_file_id, old));
                }
                in_update = false;
            }
            continue;
        }
        if !in_update {
            continue;
        }
        if line == "@@" || line.starts_with("@@ ") {
            if let Some(old) = cur_old.take() {
                file_hunks.push((cur_file_id, old));
            }
            cur_old = Some(Vec::new());
            continue;
        }
        let bucket = cur_old.get_or_insert_with(Vec::new);
        if let Some(rest) = line.strip_prefix([' ', '-']) {
            bucket.push(rest);
        } else if line.is_empty() {
            bucket.push("");
        }
    }
    if let Some(old) = cur_old.take() {
        file_hunks.push((cur_file_id, old));
    }

    let global_total = file_hunks.len();
    let matched_pos = file_hunks
        .iter()
        .position(|(_, old)| *old == expected_lines)?;
    let target_file_id = file_hunks.get(matched_pos)?.0;
    let file_total = file_hunks
        .iter()
        .filter(|(fid, _)| *fid == target_file_id)
        .count();
    let file_idx = file_hunks
        .get(..=matched_pos)?
        .iter()
        .filter(|(fid, _)| *fid == target_file_id)
        .count();
    Some((
        file_idx,
        file_total,
        matched_pos.saturating_add(1),
        global_total,
    ))
}

/// Script language of a CodeMode call when the arguments or tool kind reveal it.
#[must_use]
pub fn script_language(is_custom: bool, arguments: &str) -> Option<String> {
    if is_custom {
        return Some("js".to_owned());
    }
    let parsed = serde_json::from_str::<serde_json::Value>(arguments).ok()?;
    let obj = parsed.as_object()?;
    let declared = ["language", "lang", "runtime"]
        .iter()
        .find_map(|key| obj.get(*key).and_then(serde_json::Value::as_str));
    match declared.map(str::to_ascii_lowercase).as_deref() {
        Some("py" | "python" | "python3") => Some("py".to_owned()),
        Some("js" | "javascript" | "ts" | "typescript" | "node" | "bun") => Some("js".to_owned()),
        Some("sh" | "bash" | "shell") => Some("sh".to_owned()),
        Some(_) | None => obj.contains_key("code").then(|| "js".to_owned()),
    }
}

/// Patch body of a patch tool call, whether it arrived as raw V4A text or inside a JSON field.
fn extract_patch_field(arguments: &str) -> String {
    let trimmed = arguments.trim();
    if trimmed.starts_with('{')
        && let Ok(serde_json::Value::Object(map)) =
            serde_json::from_str::<serde_json::Value>(trimmed)
    {
        for key in ["patch", "patchText", "patch_text", "input"] {
            if let Some(text) = map.get(key).and_then(serde_json::Value::as_str) {
                return text.replace("\r\n", "\n").trim().to_owned();
            }
        }
    }
    trimmed.replace("\r\n", "\n")
}

/// `true` when the gateway rewrote a V4A patch (fences, missing envelope, merged hunks) before
/// forwarding it to the client.
#[must_use]
pub fn patch_was_repaired(client_tool: &str, wire_arguments: &str, client_arguments: &str) -> bool {
    let name = client_tool.trim();
    let is_patch_tool =
        name.eq_ignore_ascii_case("apply_patch") || name.eq_ignore_ascii_case("patch");
    is_patch_tool && extract_patch_field(wire_arguments) != extract_patch_field(client_arguments)
}

/// A tool result observed in an incoming request.
#[derive(Clone, Debug)]
pub struct ObservedToolResult<'a> {
    pub call_id: &'a str,
    pub output: &'a str,
    pub is_error: bool,
    pub images: Vec<ToolOutputImage>,
}

/// Tool results in the trailing user messages of a request (after the last assistant message),
/// with the image blocks that follow each result attributed to it.
#[must_use]
pub fn trailing_tool_results(messages: &[CanonicalMessage]) -> Vec<ObservedToolResult<'_>> {
    let mut out: Vec<ObservedToolResult<'_>> = Vec::new();
    for msg in trailing_messages(messages) {
        let mut attach_to: Option<usize> = None;
        for part in &msg.parts {
            match part {
                CanonicalPart::ToolResult {
                    call_id,
                    output,
                    is_error,
                } => {
                    attach_to = Some(out.len());
                    out.push(ObservedToolResult {
                        call_id,
                        output,
                        is_error: *is_error,
                        images: Vec::new(),
                    });
                }
                CanonicalPart::ImageBase64 { media_type, data } => {
                    if let Some(result) = attach_to.and_then(|idx| out.get_mut(idx)) {
                        result.images.push(ToolOutputImage::probe(media_type, data));
                    }
                }
                CanonicalPart::Text(_)
                | CanonicalPart::Reasoning(_)
                | CanonicalPart::SignedThinking { .. }
                | CanonicalPart::RedactedThinking { .. }
                | CanonicalPart::ToolCall { .. } => {
                    attach_to = None;
                }
            }
        }
    }
    out
}

fn trailing_messages(messages: &[CanonicalMessage]) -> &[CanonicalMessage] {
    let start = messages
        .iter()
        .rposition(|m| m.role == CanonicalRole::Assistant)
        .map_or(0, |idx| idx.saturating_add(1));
    messages.get(start..).unwrap_or_default()
}

/// One selector shared by the count and detail passes. Matching only needs IDs, not
/// result text or image dimensions.
pub(crate) struct TurnCallSelection<'a> {
    task_key: String,
    result_keys: HashSet<&'a str>,
}

impl<'a> TurnCallSelection<'a> {
    pub(crate) fn new(task_id: &str, messages: &'a [CanonicalMessage]) -> Self {
        let result_keys = trailing_messages(messages)
            .iter()
            .flat_map(|m| &m.parts)
            .filter_map(|part| match part {
                CanonicalPart::ToolResult { call_id, .. } => Some(call_key(call_id)),
                _ => None,
            })
            .collect();
        Self {
            task_key: capped_label(task_id),
            result_keys,
        }
    }

    pub(super) fn matches(&self, entry: &ToolCallEntry) -> bool {
        entry.record.task_id == self.task_key || self.result_keys.contains(entry.key.as_str())
    }
}
