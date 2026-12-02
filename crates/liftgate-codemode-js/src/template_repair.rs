use super::*;

/// Repairs broken untagged JS template literals containing unescaped inner backticks while
/// leaving `${...}` interpolations and valid sibling templates untouched.
pub(super) fn heal_general_js_template_backticks(src: &str) -> Option<String> {
    let mut attempts = MAX_JS_HEAL_ATTEMPTS;
    let healed = heal_js_from(src, 0, JsLexState::default(), &mut attempts, 0)?;
    if healed != src && scan_js_lexical_validity(&healed, false) {
        Some(healed)
    } else {
        None
    }
}

fn heal_js_from(
    src: &str,
    start_pos: usize,
    mut state: JsLexState,
    attempts_left: &mut usize,
    depth: usize,
) -> Option<String> {
    if depth > MAX_JS_HEAL_DEPTH {
        return None;
    }

    let mut pos = start_pos;
    while let Some(tail) = src.get(pos..).filter(|s| !s.is_empty())
        && let Some(ch) = tail.chars().next()
    {
        if matches!(ch, ' ' | '\t') {
            state.saw_space = true;
            pos = pos.saturating_add(1);
            continue;
        }
        if matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
            state.saw_newline = true;
            state.saw_space = true;
            pos = pos.saturating_add(ch.len_utf8());
            continue;
        }
        if tail.starts_with("//") {
            pos = tail
                .find('\n')
                .map_or(src.len(), |nl| pos.saturating_add(nl + 1));
            state.saw_newline = true;
            state.saw_space = true;
            continue;
        }
        if tail.starts_with("/*") {
            let rel_end = src
                .get(pos.saturating_add(2)..)
                .and_then(|r| r.find("*/"))?;
            let comment_body = src
                .get(pos.saturating_add(2)..pos.saturating_add(2 + rel_end))
                .unwrap_or_default();
            if comment_body.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
                state.saw_newline = true;
            }
            state.saw_space = true;
            pos = pos.saturating_add(rel_end + 4);
            continue;
        }

        match state.prev {
            JsLexPrev::UntaggedTemplate { orphan_stmt }
                if !is_legal_after_string_or_template(
                    tail,
                    state.saw_newline,
                    orphan_stmt,
                    true,
                ) =>
            {
                return None;
            }
            JsLexPrev::QuotedString
                if !is_legal_after_string_or_template(tail, state.saw_newline, false, false) =>
            {
                return None;
            }
            _ => {}
        }

        match ch {
            '`' => {
                if matches!(
                    state.prev,
                    JsLexPrev::QuotedString | JsLexPrev::UntaggedTemplate { .. } | JsLexPrev::Dot
                ) && !state.saw_newline
                {
                    return None;
                }
                let is_tagged = !state.saw_newline
                    && !state.saw_space
                    && matches!(
                        state.prev,
                        JsLexPrev::Ident { can_tag: true, .. } | JsLexPrev::Atom
                    );
                let string_raw_tag_start = if is_tagged {
                    find_preceding_string_raw_tag(src, start_pos, pos)
                } else {
                    None
                };
                let orphan_stmt = !is_tagged
                    && (state.prev == JsLexPrev::StmtStart
                        || (state.saw_newline
                            && matches!(
                                state.prev,
                                JsLexPrev::Atom
                                    | JsLexPrev::QuotedString
                                    | JsLexPrev::Ident { can_tag: true, .. }
                                    | JsLexPrev::UntaggedTemplate { .. }
                            )));

                let candidates = collect_unescaped_template_ticks(src, pos.saturating_add(1))?;
                for cand_close in candidates {
                    let Some(raw_body) = src.get(pos.saturating_add(1)..cand_close) else {
                        continue;
                    };
                    let is_multiline = raw_body.contains(['\n', '\r', '\u{2028}', '\u{2029}']);
                    if !candidate_close_has_plausible_follower(
                        src,
                        cand_close,
                        orphan_stmt,
                        is_multiline,
                    ) {
                        continue;
                    }
                    if *attempts_left == 0 {
                        return None;
                    }
                    *attempts_left = attempts_left.saturating_sub(1);

                    let mut next_state = state.clone();
                    next_state.prev = if is_tagged {
                        JsLexPrev::Atom
                    } else {
                        JsLexPrev::UntaggedTemplate { orphan_stmt }
                    };
                    next_state.saw_newline = false;
                    next_state.saw_space = false;

                    let after_close = cand_close.saturating_add(1);
                    // Fast-path: if the remainder is already lexically valid, no deeper recursion needed!
                    let healed_rem =
                        if scan_js_lexical_from(src, after_close, next_state.clone(), true).is_ok()
                        {
                            src.get(after_close..)?.to_owned()
                        } else if let Some(rem) = heal_js_from(
                            src,
                            after_close,
                            next_state,
                            attempts_left,
                            depth.saturating_add(1),
                        ) {
                            rem
                        } else {
                            continue;
                        };

                    if let Some(tag_start) = string_raw_tag_start {
                        let Some(replacement_expr) = heal_string_raw_template(raw_body) else {
                            continue;
                        };
                        let prefix = src.get(start_pos..tag_start)?;
                        let mut out = String::with_capacity(
                            prefix.len() + replacement_expr.len() + healed_rem.len(),
                        );
                        out.push_str(prefix);
                        out.push_str(&replacement_expr);
                        out.push_str(&healed_rem);
                        return Some(out);
                    }

                    let healed_body = match escape_unescaped_template_backticks(raw_body) {
                        TemplateHealOutcome::Unchanged => raw_body.to_owned(),
                        TemplateHealOutcome::Healed(h) => h,
                        TemplateHealOutcome::DepthExceeded => continue,
                    };

                    let prefix = src.get(start_pos..pos.saturating_add(1))?;
                    let mut out = String::with_capacity(
                        prefix.len() + healed_body.len() + 1 + healed_rem.len(),
                    );
                    out.push_str(prefix);
                    out.push_str(&healed_body);
                    out.push('`');
                    out.push_str(&healed_rem);
                    return Some(out);
                }
                return None;
            }
            '\'' | '"' => {
                let (end, closed) = skip_js_quoted_string_checked(src, pos, ch);
                if !closed {
                    return None;
                }
                pos = end;
                state.prev = JsLexPrev::QuotedString;
                state.saw_newline = false;
                state.saw_space = false;
            }
            '/' => {
                let regex_allowed = matches!(
                    state.prev,
                    JsLexPrev::StmtStart
                        | JsLexPrev::Operator
                        | JsLexPrev::Ident {
                            allows_regex: true,
                            ..
                        }
                ) || state.saw_newline;
                if regex_allowed && let Some(end) = try_skip_js_regex_literal(src, pos) {
                    pos = end;
                    state.prev = JsLexPrev::Atom;
                    state.saw_newline = false;
                    state.saw_space = false;
                } else {
                    pos = pos.saturating_add(if tail.starts_with("/=") { 2 } else { 1 });
                    state.prev = JsLexPrev::Operator;
                    state.saw_newline = false;
                    state.saw_space = false;
                }
            }
            '(' | '[' | '{' => {
                state.delim_stack.push(ch);
                pos = pos.saturating_add(1);
                state.prev = if ch == '{' {
                    JsLexPrev::StmtStart
                } else {
                    JsLexPrev::Operator
                };
                state.saw_newline = false;
                state.saw_space = false;
            }
            ')' | ']' | '}' => {
                let expected = match ch {
                    ')' => '(',
                    ']' => '[',
                    _ => '{',
                };
                if state.delim_stack.pop() != Some(expected) {
                    return None;
                }
                pos = pos.saturating_add(1);
                state.prev = if ch == '}' {
                    JsLexPrev::StmtStart
                } else {
                    JsLexPrev::Atom
                };
                state.saw_newline = false;
                state.saw_space = false;
            }
            ';' => {
                pos = pos.saturating_add(1);
                state.prev = JsLexPrev::StmtStart;
                state.saw_newline = false;
                state.saw_space = false;
            }
            '?' if tail.starts_with("?.")
                && !tail
                    .get(2..)
                    .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit())) =>
            {
                pos = pos.saturating_add(2);
                state.prev = JsLexPrev::Dot;
                state.saw_newline = false;
                state.saw_space = false;
            }
            '.' => {
                if tail.starts_with("...") {
                    pos = pos.saturating_add(3);
                    state.prev = JsLexPrev::Operator;
                } else if tail
                    .get(1..)
                    .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()))
                {
                    pos = skip_js_number_literal(src, pos);
                    state.prev = JsLexPrev::Atom;
                } else {
                    pos = pos.saturating_add(1);
                    state.prev = JsLexPrev::Dot;
                }
                state.saw_newline = false;
                state.saw_space = false;
            }
            '#' => {
                let after_hash = src.get(pos.saturating_add(1)..)?;
                let next_ch = after_hash.chars().next()?;
                if !is_js_ident_start(next_ch) {
                    return None;
                }
                let (_, end) = scan_js_ident(src, pos.saturating_add(1));
                pos = end;
                state.prev = JsLexPrev::Ident {
                    can_tag: true,
                    allows_regex: false,
                };
                state.saw_newline = false;
                state.saw_space = false;
            }
            '+' | '-' if tail.starts_with("++") || tail.starts_with("--") => {
                pos = pos.saturating_add(2);
                if matches!(state.prev, JsLexPrev::StmtStart | JsLexPrev::Operator) {
                    state.prev = JsLexPrev::Operator;
                } else {
                    state.prev = JsLexPrev::Atom;
                }
                state.saw_newline = false;
                state.saw_space = false;
            }
            _ if is_js_ident_start(ch) => {
                let (word, end) = scan_js_ident(src, pos);
                pos = end;
                state.prev = JsLexPrev::Ident {
                    can_tag: !js_keyword_cannot_tag_template(word),
                    allows_regex: js_keyword_allows_regex(word),
                };
                state.saw_newline = false;
                state.saw_space = false;
            }
            _ if ch.is_ascii_digit() => {
                pos = skip_js_number_literal(src, pos);
                state.prev = JsLexPrev::Atom;
                state.saw_newline = false;
                state.saw_space = false;
            }
            _ => {
                let op_len = scan_js_operator_len(tail)?;
                pos = pos.saturating_add(op_len);
                state.prev = JsLexPrev::Operator;
                state.saw_newline = false;
                state.saw_space = false;
            }
        }
    }

    if matches!(
        state.prev,
        JsLexPrev::UntaggedTemplate { orphan_stmt: true }
    ) {
        return None;
    }
    if !state.delim_stack.is_empty() {
        return None;
    }
    Some(src.get(start_pos..)?.to_owned())
}

/// Collects all unescaped `` ` `` byte offsets after `body_start` at `${...}` depth 0.
fn collect_unescaped_template_ticks(src: &str, body_start: usize) -> Option<Vec<usize>> {
    let mut out = Vec::new();
    let mut pos = body_start;
    let mut escaped = false;
    while let Some(tail) = src.get(pos..)
        && let Some(ch) = tail.chars().next()
    {
        if escaped {
            escaped = false;
            pos = pos.saturating_add(ch.len_utf8());
            continue;
        }
        if ch == '\\' {
            escaped = true;
            pos = pos.saturating_add(1);
            continue;
        }
        if ch == '$'
            && src
                .get(pos.saturating_add(1)..)
                .is_some_and(|r| r.starts_with('{'))
        {
            let expr_start = pos.saturating_add(2);
            match skip_js_brace_expr_checked(src, expr_start) {
                JsScanOutcome::Closed(after_brace) => {
                    let expr_end = after_brace.saturating_sub(1);
                    let valid_interp = src
                        .get(expr_start..expr_end)
                        .is_some_and(|expr| is_valid_template_interpolation_expr(expr, false));
                    if valid_interp {
                        pos = after_brace;
                    } else {
                        pos = expr_start;
                    }
                    continue;
                }
                JsScanOutcome::Unclosed(_) => {
                    pos = expr_start;
                    continue;
                }
                JsScanOutcome::DepthExceeded => return None,
            }
        }
        if ch == '`' {
            out.push(pos);
        }
        pos = pos.saturating_add(ch.len_utf8());
    }
    Some(out)
}

/// O(1) lookahead rejecting candidate closing backticks that are immediately followed on the
/// same line by an identifier (like `lg` in `` `lg auto-update` ``), number, quote, or backtick.
fn candidate_close_has_plausible_follower(
    src: &str,
    cand_close: usize,
    orphan_stmt: bool,
    body_is_multiline: bool,
) -> bool {
    let mut pos = cand_close.saturating_add(1);
    let mut saw_newline = false;
    while let Some(tail) = src.get(pos..).filter(|s| !s.is_empty())
        && let Some(ch) = tail.chars().next()
    {
        if matches!(ch, ' ' | '\t') {
            pos = pos.saturating_add(1);
            continue;
        }
        if matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
            saw_newline = true;
            pos = pos.saturating_add(ch.len_utf8());
            continue;
        }
        if tail.starts_with("//") {
            pos = tail
                .find('\n')
                .map_or(src.len(), |nl| pos.saturating_add(nl + 1));
            saw_newline = true;
            continue;
        }
        if tail.starts_with("/*") {
            let Some(rel_end) = src.get(pos.saturating_add(2)..).and_then(|r| r.find("*/")) else {
                return false;
            };
            let comment_body = src
                .get(pos.saturating_add(2)..pos.saturating_add(2 + rel_end))
                .unwrap_or_default();
            if comment_body.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
                saw_newline = true;
            }
            pos = pos.saturating_add(rel_end + 4);
            continue;
        }
        if body_is_multiline && is_js_ident_start(ch) {
            let (word, _) = scan_js_ident(tail, 0);
            if matches!(word, "in" | "instanceof") {
                return false;
            }
        }
        return is_legal_after_string_or_template(tail, saw_newline, orphan_stmt, true);
    }
    !orphan_stmt
}

/// If `src[start_pos..open_tick_pos]` ends with a `String.raw` tag expression, returns the byte
/// offset where `String` begins so `String.raw\`...\`` can be losslessly rewritten without
/// injecting literal `\` characters into the raw output string.
fn find_preceding_string_raw_tag(
    src: &str,
    start_pos: usize,
    open_tick_pos: usize,
) -> Option<usize> {
    let before = src.get(start_pos..open_tick_pos)?;
    let without_raw = before.strip_suffix("raw")?.trim_end_matches([' ', '\t']);
    let without_dot = without_raw.strip_suffix('.')?.trim_end_matches([' ', '\t']);
    let prefix = without_dot.strip_suffix("String")?;
    let prev_ch = prefix.chars().next_back();
    if prev_ch.is_some_and(|c| is_js_ident_continue(c) || c == '.') {
        return None;
    }
    Some(start_pos + prefix.len())
}

/// Rewrites a broken `String.raw\`<raw_body>\`` literal while preserving exact raw character
/// semantics (no stray `\` added before `` ` `` or `${}`).
///
/// - When `<raw_body>` contains no valid JS `${expr}` interpolations, emits a double-quoted JS
///   string literal encoding `<raw_body>` verbatim.
/// - When `<raw_body>` mixes valid JS `${expr}` interpolations with raw backslashes / backticks,
///   emits an untagged template literal with static `\` -> `\\`, `` ` `` -> `` \` ``, and
///   non-JS `${` -> `\${`.
fn heal_string_raw_template(raw_body: &str) -> Option<String> {
    let mut segments: Vec<StringRawPart<'_>> = Vec::new();
    let mut seg_start = 0usize;
    let mut pos = 0usize;
    let mut has_valid_interp = false;

    while let Some(tail) = raw_body.get(pos..).filter(|s| !s.is_empty())
        && let Some(ch) = tail.chars().next()
    {
        if ch == '\\' {
            let step = 1 + tail
                .get(1..)
                .and_then(|r| r.chars().next())
                .map_or(0, char::len_utf8);
            pos = pos.saturating_add(step);
            continue;
        }
        if tail.starts_with("${") {
            let expr_start = pos.saturating_add(2);
            if let JsScanOutcome::Closed(after_brace) =
                skip_js_brace_expr_checked(raw_body, expr_start)
            {
                let expr_end = after_brace.saturating_sub(1);
                if let Some(expr_slice) = raw_body.get(expr_start..expr_end)
                    && is_valid_template_interpolation_expr(expr_slice, false)
                {
                    has_valid_interp = true;
                    segments.push(StringRawPart::Static(raw_body.get(seg_start..pos)?));
                    segments.push(StringRawPart::Interp(expr_slice));
                    pos = after_brace;
                    seg_start = pos;
                    continue;
                }
            }
        }
        pos = pos.saturating_add(ch.len_utf8());
    }

    if !has_valid_interp {
        return Some(encode_js_double_quoted_string(raw_body));
    }

    segments.push(StringRawPart::Static(raw_body.get(seg_start..)?));
    let mut out = String::with_capacity(raw_body.len() + 16);
    out.push('`');
    for part in segments {
        match part {
            StringRawPart::Static(raw_seg) => {
                let mut chars = raw_seg.chars().peekable();
                while let Some(c) = chars.next() {
                    match c {
                        '\\' => out.push_str("\\\\"),
                        '`' => out.push_str("\\`"),
                        '$' if chars.peek() == Some(&'{') => out.push_str("\\$"),
                        '\r' => {
                            if chars.peek() == Some(&'\n') {
                                let _ = chars.next();
                                out.push_str("\\r\\n");
                            } else {
                                out.push_str("\\r");
                            }
                        }
                        other => out.push(other),
                    }
                }
            }
            StringRawPart::Interp(expr) => {
                out.push_str("${");
                out.push_str(expr);
                out.push('}');
            }
        }
    }
    out.push('`');
    Some(out)
}

enum StringRawPart<'a> {
    Static(&'a str),
    Interp(&'a str),
}

fn encode_js_double_quoted_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 16);
    out.push('"');
    for ch in raw.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if c.is_control() => {
                let code = c as u32;
                out.push_str(&format!("\\u{code:04x}"));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
