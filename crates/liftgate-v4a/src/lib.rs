//! V4A patch normalization, repair and preflight.
use std::mem;
use thiserror::Error;
/// Normalizes an `apply_patch` payload across XML and native MCP channels:
/// 1. Strips accidental markdown code fences, JSON object/string wrappers, and CRLF line endings.
/// 2. Unescapes single-line double-escaped `\n` patches (`"*** Begin Patch\\n..."`).
/// 3. Translates standard unified git diffs (`--- a/p` + `+++ b/p`) into V4A patches when V4A
///    headers are absent, and restores omitted outer `*** Begin Patch` / `*** End Patch` markers.
/// 4. Repairs stripped blank context/add lines (`""` -> `" "` in `Update File`, `"+"` in `Add File`)
///    that would otherwise fail Codex's Lark grammar.
/// 5. Coalesces duplicate `*** Update File: <same_path>` blocks into a single file operation so
///    Codex never aborts with `invalid patch: multiple operations target <path>`.
#[must_use]
pub fn normalize_apply_patch_text(raw: &str) -> String {
    let mut text = strip_optional_code_fence(raw).trim().to_owned();
    if text.starts_with('{')
        && text.ends_with('}')
        && let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(&text)
    {
        for key in ["patch", "input", "diff", "content"] {
            if let Some(s) = map.get(key).and_then(serde_json::Value::as_str) {
                text = strip_optional_code_fence(s).trim().to_owned();
                break;
            }
        }
    } else if text.starts_with('"')
        && text.ends_with('"')
        && let Ok(unquoted) = serde_json::from_str::<String>(&text)
    {
        text = strip_optional_code_fence(&unquoted).trim().to_owned();
    }

    if text.contains('\r') {
        text = text.replace("\r\n", "\n").replace('\r', "\n");
    }

    if !text.contains("*** Begin Patch\n") && text.contains("*** Begin Patch\\n") {
        text = unescape_lenient_json_string(&text);
        if text.contains('\r') {
            text = text.replace("\r\n", "\n").replace('\r', "\n");
        }
    }
    if !text.contains("\n*** End Patch")
        && let Some(stem) = text.strip_suffix("\\n*** End Patch")
    {
        text = format!("{stem}\n*** End Patch");
    }

    if !text.contains("*** Begin Patch")
        && !starts_with_v4a_file_header(&text)
        && let Some(converted) = try_convert_unified_diff_to_v4a(&text)
    {
        return coalesce_and_repair_v4a_patch(&converted);
    }

    if !text.contains("*** Begin Patch") && starts_with_v4a_file_header(&text) {
        text = format!("*** Begin Patch\n{text}");
    }

    let framed = if let Some(begin_idx) = text.find("*** Begin Patch")
        && let Some(from_begin) = text.get(begin_idx..)
    {
        if let Some(end_rel) = from_begin.rfind("*** End Patch") {
            let end_marker_end = end_rel + "*** End Patch".len();
            if let Some(after_end) = from_begin.get(end_marker_end..)
                && after_end.chars().all(|c| c.is_whitespace() || c == '`')
                && let Some(clean_patch) = from_begin.get(..end_marker_end)
            {
                clean_patch.to_owned()
            } else {
                from_begin.trim_end().to_owned()
            }
        } else if contains_v4a_file_header(from_begin) {
            format!("{}\n*** End Patch", from_begin.trim_end())
        } else {
            from_begin.trim_end().to_owned()
        }
    } else {
        return text.trim().to_owned();
    };

    coalesce_and_repair_v4a_patch(&framed)
}

/// Structured 0-RTT structural preflight failure for V4A `apply_patch` payloads.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ApplyPatchPreflightError {
    #[error(
        "Empty `patch`: provide a non-empty V4A patch starting with '*** Begin Patch' and ending with '*** End Patch'."
    )]
    EmptyPatch,
    #[error(
        "Invalid `apply_patch` header: patch must start with '*** Begin Patch' followed by '*** Update File: <path>', '*** Add File: <path>', or '*** Delete File: <path>'."
    )]
    MissingBeginHeader,
    #[error(
        "Invalid `apply_patch` framing: patch must start with '*** Begin Patch\\n' and end with '*** End Patch'."
    )]
    InvalidFraming,
    #[error(
        "Invalid `apply_patch`: patch contains zero file operations; include at least one '*** Update File: <path>', '*** Add File: <path>', or '*** Delete File: <path>'."
    )]
    ZeroFileOperations,
    #[error("Invalid `apply_patch`: '*** Add File: {path}' has no '+<line>' content lines.")]
    EmptyAddFile { path: String },
    #[error("Invalid `apply_patch`: '*** Update File: {path}' contains no '+/-' change lines.")]
    EmptyUpdateFile { path: String },
    #[error("Invalid `apply_patch` at line {line_no}: empty path in '{header}'.")]
    EmptyFilePath {
        line_no: usize,
        header: &'static str,
    },
    #[error("Invalid `apply_patch` at line {line_no}: empty destination path in '*** Move to: '.")]
    EmptyMoveDestination { line_no: usize },
    #[error(
        "Invalid `apply_patch` syntax at line {line_no} ({preview}): expected '*** Update File: <path>', '*** Add File: <path>', '*** Delete File: <path>', or '*** End Patch'."
    )]
    UnexpectedRootLine { line_no: usize, preview: String },
    #[error(
        "Invalid `apply_patch` syntax at line {line_no} in '*** Add File: {path}' ({preview}): every added file line must start with '+'."
    )]
    InvalidAddLine {
        line_no: usize,
        path: String,
        preview: String,
    },
    #[error(
        "Invalid `apply_patch` syntax at line {line_no} in '*** Update File: {path}' ({preview}): every hunk line must start with ' ' (context), '-' (remove), '+' (add), or '@@'."
    )]
    InvalidUpdateHunkLine {
        line_no: usize,
        path: String,
        preview: String,
    },
    #[error(
        "Invalid `apply_patch` syntax at line {line_no} in '*** Update File: {path}' ({preview}): '*** End of File' may only appear at the end of the file's hunks."
    )]
    TrailingLinesAfterEof {
        line_no: usize,
        path: String,
        preview: String,
    },
}

/// Validates a normalized V4A `apply_patch` payload before forwarding an MCP call to the client,
/// returning a typed [`ApplyPatchPreflightError`] with 1-based line diagnostics so models self-heal in 0-RTT.
pub fn validate_apply_patch_preflight(patch: &str) -> Result<(), ApplyPatchPreflightError> {
    let trimmed = patch.trim();
    if trimmed.is_empty() {
        return Err(ApplyPatchPreflightError::EmptyPatch);
    }
    let Some(after_begin) = trimmed.strip_prefix("*** Begin Patch") else {
        return Err(ApplyPatchPreflightError::MissingBeginHeader);
    };
    if !after_begin.starts_with('\n') || !trimmed.ends_with("*** End Patch") {
        return Err(ApplyPatchPreflightError::InvalidFraming);
    }

    enum Section<'a> {
        Root,
        Add {
            path: &'a str,
            count: usize,
        },
        Delete,
        Update {
            path: &'a str,
            has_move: bool,
            hunk_lines: usize,
            change_lines: usize,
            saw_eof: bool,
        },
    }

    let finalize_section = |sec: &Section<'_>| -> Result<(), ApplyPatchPreflightError> {
        match *sec {
            Section::Root | Section::Delete => Ok(()),
            Section::Add { path, count } => {
                if count == 0 {
                    Err(ApplyPatchPreflightError::EmptyAddFile {
                        path: path.to_owned(),
                    })
                } else {
                    Ok(())
                }
            }
            Section::Update {
                path,
                has_move,
                change_lines,
                ..
            } => {
                if !has_move && change_lines == 0 {
                    Err(ApplyPatchPreflightError::EmptyUpdateFile {
                        path: path.to_owned(),
                    })
                } else {
                    Ok(())
                }
            }
        }
    };

    let lines: Vec<&str> = trimmed.split('\n').collect();
    let last_idx = lines.len().saturating_sub(1);
    let mut section = Section::Root;
    let mut op_count = 0usize;

    for (idx, &line) in lines.iter().enumerate() {
        let line_no = idx + 1;
        if idx == 0 {
            continue;
        }
        let right_trimmed = line.trim_end();
        if idx == last_idx && right_trimmed == "*** End Patch" {
            finalize_section(&section)?;
            break;
        }
        if let Some(p) = line.strip_prefix("*** Add File: ") {
            finalize_section(&section)?;
            let path = p.trim();
            if path.is_empty() {
                return Err(ApplyPatchPreflightError::EmptyFilePath {
                    line_no,
                    header: "*** Add File: ",
                });
            }
            op_count += 1;
            section = Section::Add { path, count: 0 };
            continue;
        }
        if let Some(p) = line.strip_prefix("*** Delete File: ") {
            finalize_section(&section)?;
            let path = p.trim();
            if path.is_empty() {
                return Err(ApplyPatchPreflightError::EmptyFilePath {
                    line_no,
                    header: "*** Delete File: ",
                });
            }
            op_count += 1;
            section = Section::Delete;
            continue;
        }
        if let Some(p) = line.strip_prefix("*** Update File: ") {
            finalize_section(&section)?;
            let path = p.trim();
            if path.is_empty() {
                return Err(ApplyPatchPreflightError::EmptyFilePath {
                    line_no,
                    header: "*** Update File: ",
                });
            }
            op_count += 1;
            section = Section::Update {
                path,
                has_move: false,
                hunk_lines: 0,
                change_lines: 0,
                saw_eof: false,
            };
            continue;
        }

        match &mut section {
            Section::Root | Section::Delete => {
                return Err(ApplyPatchPreflightError::UnexpectedRootLine {
                    line_no,
                    preview: preview_patch_line(line),
                });
            }
            Section::Add { path, count } => {
                if !line.starts_with('+') {
                    return Err(ApplyPatchPreflightError::InvalidAddLine {
                        line_no,
                        path: (*path).to_owned(),
                        preview: preview_patch_line(line),
                    });
                }
                *count += 1;
            }
            Section::Update {
                path,
                has_move,
                hunk_lines,
                change_lines,
                saw_eof,
            } => {
                if *saw_eof {
                    return Err(ApplyPatchPreflightError::TrailingLinesAfterEof {
                        line_no,
                        path: (*path).to_owned(),
                        preview: preview_patch_line(line),
                    });
                }
                if *hunk_lines == 0
                    && !*has_move
                    && let Some(dst) = line.strip_prefix("*** Move to: ")
                {
                    if dst.trim().is_empty() {
                        return Err(ApplyPatchPreflightError::EmptyMoveDestination { line_no });
                    }
                    *has_move = true;
                    continue;
                }
                if right_trimmed == "*** End of File" {
                    if *hunk_lines == 0 {
                        return Err(ApplyPatchPreflightError::EmptyUpdateFile {
                            path: (*path).to_owned(),
                        });
                    }
                    *saw_eof = true;
                    continue;
                }
                let valid_hunk_line = right_trimmed == "@@"
                    || line.starts_with("@@ ")
                    || line.starts_with('+')
                    || line.starts_with('-')
                    || line.starts_with(' ')
                    || line.is_empty();
                if !valid_hunk_line {
                    return Err(ApplyPatchPreflightError::InvalidUpdateHunkLine {
                        line_no,
                        path: (*path).to_owned(),
                        preview: preview_patch_line(line),
                    });
                }
                *hunk_lines += 1;
                if line.starts_with('+') || line.starts_with('-') {
                    *change_lines += 1;
                }
            }
        }
    }

    if op_count == 0 {
        return Err(ApplyPatchPreflightError::ZeroFileOperations);
    }
    Ok(())
}

fn starts_with_v4a_file_header(s: &str) -> bool {
    let t = s.trim_start();
    t.starts_with("*** Update File: ")
        || t.starts_with("*** Add File: ")
        || t.starts_with("*** Delete File: ")
}

fn contains_v4a_file_header(s: &str) -> bool {
    s.contains("\n*** Update File: ")
        || s.contains("\n*** Add File: ")
        || s.contains("\n*** Delete File: ")
}

fn preview_patch_line(line: &str) -> String {
    let mut end = line.len().min(64);
    while end > 0 && !line.is_char_boundary(end) {
        end -= 1;
    }
    format!("{:?}", line.get(..end).unwrap_or_default())
}

fn coalesce_and_repair_v4a_patch(framed: &str) -> String {
    if framed == "*** Begin Patch\n*** End Patch" {
        return framed.to_owned();
    }
    let Some(after_begin) = framed.strip_prefix("*** Begin Patch\n") else {
        return framed.to_owned();
    };
    let Some(inner) = after_begin.strip_suffix("\n*** End Patch") else {
        return framed.to_owned();
    };

    enum V4aOp {
        Add {
            path: String,
            lines: Vec<String>,
        },
        Delete {
            path: String,
        },
        Update {
            path: String,
            move_to: Option<String>,
            lines: Vec<String>,
        },
    }

    let mut ops: Vec<V4aOp> = Vec::new();
    let mut in_root_gap = false;
    for line in inner.split('\n') {
        let right_trimmed = line.trim_end();
        if right_trimmed == "*** End Patch" || right_trimmed == "*** Begin Patch" {
            in_root_gap = true;
            continue;
        }
        if let Some(p) = line.strip_prefix("*** Add File: ") {
            in_root_gap = false;
            ops.push(V4aOp::Add {
                path: p.trim().to_owned(),
                lines: Vec::new(),
            });
            continue;
        }
        if let Some(p) = line.strip_prefix("*** Delete File: ") {
            in_root_gap = false;
            ops.push(V4aOp::Delete {
                path: p.trim().to_owned(),
            });
            continue;
        }
        if let Some(p) = line.strip_prefix("*** Update File: ") {
            in_root_gap = false;
            ops.push(V4aOp::Update {
                path: p.trim().to_owned(),
                move_to: None,
                lines: Vec::new(),
            });
            continue;
        }
        if in_root_gap {
            if right_trimmed.trim().is_empty() || right_trimmed.starts_with("```") {
                continue;
            }
            return framed.to_owned();
        }

        match ops.last_mut() {
            None | Some(V4aOp::Delete { .. }) => {
                if line.trim().is_empty() {
                    continue;
                }
                return framed.to_owned();
            }
            Some(V4aOp::Add { lines, .. }) => {
                lines.push(line.to_owned());
            }
            Some(V4aOp::Update { move_to, lines, .. }) => {
                if lines.is_empty()
                    && move_to.is_none()
                    && let Some(dst) = line.strip_prefix("*** Move to: ")
                {
                    *move_to = Some(dst.trim().to_owned());
                } else {
                    lines.push(line.to_owned());
                }
            }
        }
    }

    for op in &mut ops {
        match op {
            V4aOp::Delete { .. } => {}
            V4aOp::Add { lines, .. } => {
                while lines.last().is_some_and(String::is_empty) {
                    let _ = lines.pop();
                }
                for ln in lines {
                    if ln.is_empty() {
                        ln.push('+');
                    }
                }
            }
            V4aOp::Update { lines, .. } => {
                while lines.last().is_some_and(String::is_empty) {
                    let _ = lines.pop();
                }
                for ln in lines {
                    if ln.is_empty() {
                        ln.push(' ');
                    }
                }
            }
        }
    }

    let mut coalesced: Vec<V4aOp> = Vec::with_capacity(ops.len());
    for op in ops {
        match op {
            V4aOp::Update {
                path,
                move_to: None,
                lines: mut extra,
            } => {
                let mut merged = false;
                for prev in coalesced.iter_mut().rev() {
                    match prev {
                        V4aOp::Delete { path: p } | V4aOp::Add { path: p, .. } if *p == path => {
                            break;
                        }
                        V4aOp::Update {
                            path: p,
                            move_to: Some(dst),
                            ..
                        } if *p == path || *dst == path => {
                            break;
                        }
                        V4aOp::Update {
                            path: p,
                            move_to: None,
                            lines: existing,
                        } if *p == path => {
                            if !extra.is_empty() {
                                merge_v4a_update_lines(existing, &mut extra);
                            }
                            merged = true;
                            break;
                        }
                        V4aOp::Delete { .. } | V4aOp::Add { .. } | V4aOp::Update { .. } => {}
                    }
                }
                if !merged {
                    coalesced.push(V4aOp::Update {
                        path,
                        move_to: None,
                        lines: extra,
                    });
                }
            }
            other => coalesced.push(other),
        }
    }

    for op in &mut coalesced {
        if let V4aOp::Update { lines, .. } = op {
            normalize_update_hunk_headers(lines);
            compact_and_split_update_hunks(lines);
        }
    }

    let mut out = String::with_capacity(framed.len() + 16);
    out.push_str("*** Begin Patch\n");
    for op in coalesced {
        match op {
            V4aOp::Add { path, lines } => {
                out.push_str("*** Add File: ");
                out.push_str(&path);
                out.push('\n');
                for ln in lines {
                    out.push_str(&ln);
                    out.push('\n');
                }
            }
            V4aOp::Delete { path } => {
                out.push_str("*** Delete File: ");
                out.push_str(&path);
                out.push('\n');
            }
            V4aOp::Update {
                path,
                move_to,
                lines,
            } => {
                out.push_str("*** Update File: ");
                out.push_str(&path);
                out.push('\n');
                if let Some(dst) = move_to {
                    out.push_str("*** Move to: ");
                    out.push_str(&dst);
                    out.push('\n');
                }
                for ln in lines {
                    out.push_str(&ln);
                    out.push('\n');
                }
            }
        }
    }
    out.push_str("*** End Patch");
    out
}

/// Parses a unified-diff hunk header (`@@ -old +new @@ <trailing>`) or whitespace-padded `@@ `,
/// returning `Some(trailing_trimmed)`. Returns `None` on native V4A `@@ <context>` headers.
fn parse_unified_hunk_header_trailing(line: &str) -> Option<&str> {
    let after_at = line.strip_prefix("@@ ")?;
    if after_at.trim().is_empty() {
        return Some("");
    }
    let after_minus = after_at.strip_prefix('-')?;
    let (old_range, rest) = after_minus.split_once(' ')?;
    if old_range.is_empty() || !old_range.bytes().all(|b| b.is_ascii_digit() || b == b',') {
        return None;
    }
    let after_plus = rest.strip_prefix('+')?;
    let (new_range, after_ranges) = after_plus.split_once(' ')?;
    if new_range.is_empty() || !new_range.bytes().all(|b| b.is_ascii_digit() || b == b',') {
        return None;
    }
    Some(after_ranges.strip_prefix("@@")?.trim())
}

/// Extracts the trailing context anchor from either a unified-diff header (`@@ -L,C +L,C @@ <ctx>`)
/// or a native V4A hunk header (`@@` / `@@ <ctx>`).
fn extract_hunk_header_anchor(line: &str) -> Option<&str> {
    if line == "@@" {
        return Some("");
    }
    if let Some(trailing) = parse_unified_hunk_header_trailing(line) {
        return Some(trailing);
    }
    line.strip_prefix("@@ ").map(str::trim)
}

/// Normalizes unified-diff (`@@ -L,C +L,C @@ <xfuncname>`) and native V4A (`@@ <ctx>`) headers
/// across an `Update` file's hunks after coalescing, splitting, and EOF reordering.
///
/// Because V4A's file cursor advances monotonically, repeating an earlier `@@ <ctx>` anchor or
/// duplicating the hunk's own first context/removed line fails with `Failed to find context`.
/// Whenever `<ctx>` was already seen in earlier anchors/old-lines or matches the hunk's first
/// old-line, we collapse the header to bare `@@` and rely on the hunk's explicit context lines.
fn normalize_update_hunk_headers(lines: &mut [String]) {
    if !lines
        .iter()
        .any(|line| extract_hunk_header_anchor(line).is_some())
    {
        return;
    }
    let mut seen_old_or_anchors = std::collections::HashSet::new();
    for idx in 0..lines.len() {
        let Some((line, following)) = lines.get_mut(idx..).and_then(<[String]>::split_first_mut)
        else {
            break;
        };
        if let Some(trailing) = extract_hunk_header_anchor(line) {
            let drop_anchor = trailing.is_empty()
                || seen_old_or_anchors.contains(trailing)
                || following
                    .iter()
                    .take_while(|line| {
                        *line != "@@" && !line.starts_with("@@ ") && !line.starts_with("*** ")
                    })
                    .find_map(|line| line.strip_prefix([' ', '-']))
                    .is_some_and(|old| old.trim() == trailing);
            if drop_anchor {
                *line = "@@".to_owned();
            } else {
                seen_old_or_anchors.insert(trailing.to_owned());
                *line = format!("@@ {trailing}");
            }
        } else if let Some(anchor) = line.strip_prefix([' ', '-']) {
            let anchor = anchor.trim();
            if !anchor.is_empty() {
                seen_old_or_anchors.insert(anchor.to_owned());
            }
        }
    }
}

/// Minimum consecutive unchanged context lines between two edit clusters before splitting a
/// single oversized V4A hunk into two surgical `@@` hunks.
const SPLIT_INTERNAL_CONTEXT_RUN_MIN_LINES: usize = 7;

/// Maximum outer unchanged context lines retained when the inner 3 lines adjacent to the edit
/// already form a strong, unambiguous anchor.
const MAX_OUTER_CONTEXT_LINES_BEFORE_TRIM: usize = 4;
const SURGICAL_CONTEXT_KEEP_LINES: usize = 3;

struct ParsedUpdateHunk {
    header: Option<String>,
    body: Vec<String>,
    has_eof: bool,
}

fn is_trivial_structural_line(trimmed: &str) -> bool {
    matches!(
        trimmed,
        "" | "{"
            | "}"
            | "};"
            | "},"
            | ")"
            | ");"
            | "),"
            | "]"
            | "];"
            | "],"
            | "else {"
            | "} else {"
            | "break;"
            | "continue;"
            | "return;"
            | "Ok(())"
            | "---"
            | "```"
    )
}

fn context_slice_is_strong_anchor(ctx_lines: &[String]) -> bool {
    let mut meaningful_chars = 0usize;
    let mut max_line_chars = 0usize;
    for line in ctx_lines {
        let content = line
            .strip_prefix([' ', '-'])
            .unwrap_or(line.as_str())
            .trim();
        if is_trivial_structural_line(content) {
            continue;
        }
        let non_ws = content.chars().filter(|c| !c.is_whitespace()).count();
        meaningful_chars = meaningful_chars.saturating_add(non_ws);
        max_line_chars = max_line_chars.max(non_ws);
    }
    meaningful_chars >= 26 && max_line_chars >= 14
}

/// Splits bloated multi-edit hunks across long unchanged ` ` runs (`>= 7` lines) and trims
/// excessive outer context (`> 4` lines) down to the 3 nearest lines when those 3 lines already
/// form a high-entropy anchor, preventing stale lines far from the edit site from aborting the
/// entire atomic `apply_patch` call.
fn compact_and_split_update_hunks(lines: &mut Vec<String>) {
    if lines.len() <= MAX_OUTER_CONTEXT_LINES_BEFORE_TRIM + 2 {
        return;
    }
    let mut raw_hunks: Vec<ParsedUpdateHunk> = Vec::new();
    for line in mem::take(lines) {
        if line == "@@" || line.starts_with("@@ ") {
            raw_hunks.push(ParsedUpdateHunk {
                header: Some(line),
                body: Vec::new(),
                has_eof: false,
            });
            continue;
        }
        if line == "*** End of File" {
            if let Some(last) = raw_hunks.last_mut() {
                last.has_eof = true;
            }
            continue;
        }
        if raw_hunks.is_empty() {
            raw_hunks.push(ParsedUpdateHunk {
                header: None,
                body: Vec::new(),
                has_eof: false,
            });
        }
        if let Some(cur) = raw_hunks.last_mut() {
            cur.body.push(line);
        }
    }

    let mut split_hunks: Vec<ParsedUpdateHunk> = Vec::with_capacity(raw_hunks.len());
    for hunk in raw_hunks {
        split_hunk_on_long_context_runs(hunk, &mut split_hunks);
    }

    for hunk in &mut split_hunks {
        trim_excess_outer_hunk_context(hunk);
    }

    for hunk in split_hunks {
        if let Some(hdr) = hunk.header {
            lines.push(hdr);
        }
        lines.extend(hunk.body);
        if hunk.has_eof {
            lines.push("*** End of File".to_owned());
        }
    }
}

fn split_hunk_on_long_context_runs(hunk: ParsedUpdateHunk, out: &mut Vec<ParsedUpdateHunk>) {
    let ParsedUpdateHunk {
        mut header,
        body,
        has_eof,
    } = hunk;
    let has_change = body.iter().any(|l| l.starts_with(['+', '-']));
    if !has_change || body.len() < SPLIT_INTERNAL_CONTEXT_RUN_MIN_LINES + 2 {
        out.push(ParsedUpdateHunk {
            header,
            body,
            has_eof,
        });
        return;
    }

    let mut seg_start = 0usize;
    let mut idx = 0usize;
    let mut saw_change_in_seg = false;
    while idx < body.len() {
        if !body.get(idx).is_some_and(|line| line.starts_with(' ')) {
            saw_change_in_seg = true;
            idx += 1;
            continue;
        }
        let run_start = idx;
        while body.get(idx).is_some_and(|line| line.starts_with(' ')) {
            idx += 1;
        }
        let run_end = idx;
        let run_len = run_end - run_start;
        let has_later_change = body
            .get(run_end..)
            .is_some_and(|rest| rest.iter().any(|l| l.starts_with(['+', '-'])));
        if saw_change_in_seg
            && has_later_change
            && run_len >= SPLIT_INTERNAL_CONTEXT_RUN_MIN_LINES
            && let Some(right_head) =
                body.get(run_end.saturating_sub(SURGICAL_CONTEXT_KEEP_LINES)..run_end)
            && context_slice_is_strong_anchor(right_head)
        {
            let left_end = run_start + SURGICAL_CONTEXT_KEEP_LINES;
            if let Some(left_slice) = body.get(seg_start..left_end) {
                out.push(ParsedUpdateHunk {
                    header: header.take().or_else(|| Some("@@".to_owned())),
                    body: left_slice.to_vec(),
                    has_eof: false,
                });
            }
            header = Some("@@".to_owned());
            seg_start = run_end - SURGICAL_CONTEXT_KEEP_LINES;
            saw_change_in_seg = false;
        }
    }

    if let Some(rem) = body.get(seg_start..) {
        out.push(ParsedUpdateHunk {
            header,
            body: rem.to_vec(),
            has_eof,
        });
    }
}

fn trim_excess_outer_hunk_context(hunk: &mut ParsedUpdateHunk) {
    let Some(first_change) = hunk.body.iter().position(|l| l.starts_with(['+', '-'])) else {
        return;
    };
    if first_change > MAX_OUTER_CONTEXT_LINES_BEFORE_TRIM {
        let keep_start = first_change - SURGICAL_CONTEXT_KEEP_LINES;
        if hunk
            .body
            .get(keep_start..first_change)
            .is_some_and(context_slice_is_strong_anchor)
        {
            hunk.body.drain(..keep_start);
            if hunk.header.is_none() {
                hunk.header = Some("@@".to_owned());
            }
        }
    }

    if hunk.has_eof {
        return;
    }
    let Some(last_change) = hunk.body.iter().rposition(|l| l.starts_with(['+', '-'])) else {
        return;
    };
    let trail_start = last_change + 1;
    let trail_len = hunk.body.len().saturating_sub(trail_start);
    if trail_len > MAX_OUTER_CONTEXT_LINES_BEFORE_TRIM {
        let keep_end = trail_start + SURGICAL_CONTEXT_KEEP_LINES;
        let head_or_del_anchor = hunk.body.get(..=last_change).is_some_and(|pre| {
            let old_lines: Vec<String> = pre
                .iter()
                .filter(|l| l.starts_with([' ', '-']))
                .cloned()
                .collect();
            context_slice_is_strong_anchor(&old_lines)
        });
        let trail_anchor = hunk
            .body
            .get(trail_start..keep_end)
            .is_some_and(context_slice_is_strong_anchor);
        if head_or_del_anchor || trail_anchor {
            hunk.body.truncate(keep_end);
        }
    }
}

fn merge_v4a_update_lines(existing: &mut Vec<String>, extra: &mut Vec<String>) {
    let existing_ends_eof = existing.last().is_some_and(|l| l == "*** End of File");
    let extra_ends_eof = extra.last().is_some_and(|l| l == "*** End of File");
    if existing_ends_eof && !extra_ends_eof {
        let existing_starts_hunk = existing
            .first()
            .is_some_and(|l| l == "@@" || l.starts_with("@@ "));
        if !existing_starts_hunk {
            extra.push("@@".to_owned());
        }
        extra.append(existing);
        *existing = mem::take(extra);
        return;
    }
    if existing_ends_eof && extra_ends_eof {
        let _ = existing.pop();
    }
    let starts_with_hunk = extra
        .first()
        .is_some_and(|l| l == "@@" || l.starts_with("@@ "));
    if !existing.is_empty() && !starts_with_hunk {
        existing.push("@@".to_owned());
    }
    existing.append(extra);
}

fn try_convert_unified_diff_to_v4a(text: &str) -> Option<String> {
    if !(text.starts_with("diff --git ") || text.starts_with("--- ") || text.contains("\n--- "))
        || !text.contains("\n+++ ")
    {
        return None;
    }

    let strip_diff_path = |raw: &str, prefix: &str| -> Option<String> {
        let token = raw.split('\t').next().unwrap_or(raw).trim();
        if token == "/dev/null" {
            return None;
        }
        Some(token.strip_prefix(prefix).unwrap_or(token).to_owned())
    };

    let mut out = String::from("*** Begin Patch\n");
    let mut pending_old: Option<Option<String>> = None;
    let mut current_mode: Option<&'static str> = None;
    let mut emitted_ops = 0usize;

    let mut iter = text.split('\n').peekable();
    while let Some(line) = iter.next() {
        if line.starts_with("diff --git ") {
            current_mode = None;
            pending_old = None;
            continue;
        }
        if line.starts_with("index ")
            || line.starts_with("new file mode ")
            || line.starts_with("deleted file mode ")
            || line.starts_with("similarity index ")
            || line.starts_with("rename from ")
            || line.starts_with("rename to ")
            || line.starts_with("\\ No newline at end of file")
        {
            continue;
        }
        if let Some(old_raw) = line.strip_prefix("--- ")
            && iter.peek().is_some_and(|next| next.starts_with("+++ "))
        {
            pending_old = Some(strip_diff_path(old_raw, "a/"));
            current_mode = None;
            continue;
        }
        if let Some(old_opt) = pending_old.take()
            && let Some(new_raw) = line.strip_prefix("+++ ")
        {
            let new_opt = strip_diff_path(new_raw, "b/");
            match (old_opt, new_opt) {
                (None, Some(new_p)) => {
                    out.push_str("*** Add File: ");
                    out.push_str(&new_p);
                    out.push('\n');
                    current_mode = Some("add");
                    emitted_ops += 1;
                }
                (Some(old_p), None) => {
                    out.push_str("*** Delete File: ");
                    out.push_str(&old_p);
                    out.push('\n');
                    current_mode = Some("delete");
                    emitted_ops += 1;
                }
                (Some(old_p), Some(new_p)) => {
                    out.push_str("*** Update File: ");
                    out.push_str(&old_p);
                    out.push('\n');
                    if old_p != new_p {
                        out.push_str("*** Move to: ");
                        out.push_str(&new_p);
                        out.push('\n');
                    }
                    current_mode = Some("update");
                    emitted_ops += 1;
                }
                (None, None) => return None,
            }
            continue;
        }
        if let Some(after_at) = line.strip_prefix("@@ ") {
            if current_mode == Some("update") {
                if parse_unified_hunk_header_trailing(line).is_some() {
                    // Preserve unified range header so `coalesce_and_repair_v4a_patch` can
                    // deduplicate stale or repeated `xfuncname` anchors across hunks.
                    out.push_str(line);
                    out.push('\n');
                } else if let Some((_, ctx)) = after_at.split_once("@@") {
                    let ctx_trimmed = ctx.trim();
                    if ctx_trimmed.is_empty() {
                        out.push_str("@@\n");
                    } else {
                        out.push_str("@@ ");
                        out.push_str(ctx_trimmed);
                        out.push('\n');
                    }
                } else {
                    out.push_str("@@\n");
                }
            }
            continue;
        }
        match current_mode {
            Some("add") => {
                if line.starts_with('+') {
                    out.push_str(line);
                    out.push('\n');
                }
            }
            Some("update") => {
                if line.starts_with('+')
                    || line.starts_with('-')
                    || line.starts_with(' ')
                    || line.is_empty()
                {
                    if line.is_empty() {
                        out.push_str(" \n");
                    } else {
                        out.push_str(line);
                        out.push('\n');
                    }
                }
            }
            Some("delete" | _) | None => {}
        }
    }

    if emitted_ops == 0 {
        return None;
    }
    out.push_str("*** End Patch");
    Some(out)
}

pub fn strip_optional_code_fence(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(after_open) = trimmed.strip_prefix("```") {
        let body = if let Some((_, after_lang_line)) = after_open.split_once('\n') {
            after_lang_line
        } else {
            after_open
        };
        if let Some(stripped) = body.trim_end().strip_suffix("```") {
            return stripped.trim();
        }
    }
    trimmed
}

pub fn unescape_lenient_json_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.char_indices().peekable();
    while let Some((_, ch)) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some((_, '"')) => out.push('"'),
            Some((_, '\\')) => out.push('\\'),
            Some((_, '/')) => out.push('/'),
            Some((_, 'b')) => out.push('\u{0008}'),
            Some((_, 'f')) => out.push('\u{000C}'),
            Some((_, 'n')) => out.push('\n'),
            Some((_, 'r')) => out.push('\r'),
            Some((_, 't')) => out.push('\t'),
            Some((u_idx, 'u')) => {
                if let Some(hex4) = raw.get(u_idx + 1..u_idx + 5)
                    && let Ok(code) = u16::from_str_radix(hex4, 16)
                {
                    if let Some(decoded) = char::from_u32(u32::from(code)) {
                        for _ in 0..4 {
                            let _ = chars.next();
                        }
                        out.push(decoded);
                    } else if (0xD800..=0xDBFF).contains(&code)
                        && raw.get(u_idx + 5..u_idx + 7) == Some("\\u")
                        && let Some(lo_hex) = raw.get(u_idx + 7..u_idx + 11)
                        && let Ok(lo) = u16::from_str_radix(lo_hex, 16)
                        && (0xDC00..=0xDFFF).contains(&lo)
                        && let Some(pair_ch) = char::from_u32(
                            0x10000
                                + (((u32::from(code) - 0xD800) << 10) | (u32::from(lo) - 0xDC00)),
                        )
                    {
                        for _ in 0..10 {
                            let _ = chars.next();
                        }
                        out.push(pair_ch);
                    } else {
                        out.push_str("\\u");
                    }
                } else {
                    out.push_str("\\u");
                }
            }
            Some((_, other)) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deduplicates_repeated_and_redundant_native_v4a_hunk_headers() {
        let raw = concat!(
            "*** Begin Patch\n",
            "*** Update File: tests/integration/test_scroll/test.py\n",
            "@@ def do_test_scroll_remote_snapshot_renewal():\n",
            " def do_test_scroll_remote_snapshot_renewal():\n",
            "-    old_setup()\n",
            "+    new_setup()\n",
            "@@ def do_test_scroll_remote_snapshot_renewal():\n",
            "     step_two()\n",
            "-    old_assert()\n",
            "+    new_assert()\n",
            "@@ def do_test_scroll_remote_snapshot_renewal():\n",
            "     step_three()\n",
            "-    old_tail()\n",
            "+    new_tail()\n",
            "*** End Patch",
        );
        let normalized = normalize_apply_patch_text(raw);
        assert_eq!(
            normalized,
            concat!(
                "*** Begin Patch\n",
                "*** Update File: tests/integration/test_scroll/test.py\n",
                "@@\n",
                " def do_test_scroll_remote_snapshot_renewal():\n",
                "-    old_setup()\n",
                "+    new_setup()\n",
                "@@\n",
                "     step_two()\n",
                "-    old_assert()\n",
                "+    new_assert()\n",
                "@@\n",
                "     step_three()\n",
                "-    old_tail()\n",
                "+    new_tail()\n",
                "*** End Patch",
            )
        );
        assert!(validate_apply_patch_preflight(&normalized).is_ok());
    }

    #[test]
    fn trims_bloated_outer_context_and_splits_long_internal_unchanged_runs() {
        let raw = concat!(
            "*** Begin Patch\n",
            "*** Update File: crates/liftgate-server/src/telemetry.rs\n",
            "@@\n",
            "         let (capturing, stale_outer_line) = {\n",
            "             let mut guard = self.lock_inner();\n",
            "             guard.metrics.total_requests += 1;\n",
            "             if guard.tool_calls.pending_count() > 0 {\n",
            "                 guard.tool_calls.sweep_stale(now_ms);\n",
            "                 let _ = guard.tool_calls.complete_from_messages(messages, now_ms);\n",
            "             }\n",
            "+            let pending_flush = guard.tool_calls.take_pending_failure_flush();\n",
            "             guard.active_tasks.insert(task_id.clone(), snapshot);\n",
            "             guard.metrics.active_requests = guard.active_tasks.len();\n",
            "             let unrelated_middle_1 = compute_alpha();\n",
            "             let unrelated_middle_2 = compute_beta();\n",
            "             let unrelated_middle_3 = compute_gamma();\n",
            "             let unrelated_middle_4 = compute_delta();\n",
            "             let unrelated_middle_5 = compute_epsilon();\n",
            "             let anchor_before_second_edit = guard.context_store.is_capturing();\n",
            "-            old_call();\n",
            "+            new_call(pending_flush);\n",
            "             self.notify_change();\n",
            "*** End Patch",
        );
        let normalized = normalize_apply_patch_text(raw);
        assert!(!normalized.contains("stale_outer_line"));
        assert!(!normalized.contains("unrelated_middle_2"));
        assert_eq!(
            normalized.lines().filter(|&l| l == "@@").count(),
            2,
            "expected long internal context run to split into 2 surgical hunks:\n{normalized}"
        );
        assert!(validate_apply_patch_preflight(&normalized).is_ok());
    }

    #[test]
    fn preserves_low_entropy_brace_only_context_lines_without_trimming() {
        let raw = concat!(
            "*** Begin Patch\n",
            "*** Update File: src/lib.rs\n",
            "@@\n",
            "                 }\n",
            "             }\n",
            "         }\n",
            "     }\n",
            " }\n",
            "-const OLD: usize = 1;\n",
            "+const OLD: usize = 2;\n",
            "*** End Patch",
        );
        let normalized = normalize_apply_patch_text(raw);
        assert_eq!(normalized, raw);
    }
}
