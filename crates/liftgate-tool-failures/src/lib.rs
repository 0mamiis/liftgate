//! Client tool failure classification, privacy-safe error fingerprinting, and bounded durable
//! JSONL failure ledger (`~/.liftgate/tool-failures.jsonl`).
//!
//! Decouples long-lived tool-failure observability from both the volatile in-memory
//! `ToolCallStore` (which resets on daemon restarts) and full-context captures (which retain
//! multi-megabyte conversation histories under a tight record cap). Every non-`ok` tool call is
//! classified, fingerprinted with paths/ids/line numbers masked, scrubbed of secret-shaped tokens,
//! and persisted to an owner-only (`0600`) bounded JSONL ledger compacted atomically on overflow.

#![forbid(unsafe_code)]

use std::collections::{HashMap, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

use liftgate_types::{
    session_key::{scrub_terminal_control_noise, strip_billing_noise},
    telemetry::{ToolCallErrorKind, ToolCallRoute, ToolCallStatus, ToolFailurePattern},
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

/// Default file name inside `~/.liftgate` storing bounded failed tool-call records.
pub const TOOL_FAILURES_FILE_NAME: &str = "tool-failures.jsonl";

/// Default cap on retained failure records in [`ToolFailureLedger`].
pub const DEFAULT_MAX_FAILURE_RECORDS: usize = 2_000;

/// Default cap on serialized bytes retained in `tool-failures.jsonl` (`8 MiB`).
pub const DEFAULT_MAX_FAILURE_FILE_BYTES: usize = 8 * 1024 * 1024;

/// Default per-field byte cap on stored arguments and output excerpts (`4 KiB`).
pub const DEFAULT_MAX_FAILURE_FIELD_BYTES: usize = 4 * 1024;

/// Default number of top recurring failure patterns reported in telemetry summaries.
pub const DEFAULT_TOP_FAILURE_PATTERNS: usize = 10;

const MAX_SIGNATURE_BYTES: usize = 160;
const MAX_LABEL_BYTES: usize = 128;
const LEDGER_ENTRY_SCHEMA_VERSION: u32 = 1;

/// Configurable bounds for [`ToolFailureLedger`]; `max_records == 0` disables retention.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToolFailureLedgerLimits {
    pub max_records: usize,
    pub max_file_bytes: usize,
    pub max_field_bytes: usize,
    pub top_patterns_limit: usize,
}

impl Default for ToolFailureLedgerLimits {
    fn default() -> Self {
        Self {
            max_records: DEFAULT_MAX_FAILURE_RECORDS,
            max_file_bytes: DEFAULT_MAX_FAILURE_FILE_BYTES,
            max_field_bytes: DEFAULT_MAX_FAILURE_FIELD_BYTES,
            top_patterns_limit: DEFAULT_TOP_FAILURE_PATTERNS,
        }
    }
}

/// Errors returned when reading, compacting, or clearing `tool-failures.jsonl`.
#[derive(Debug, Error)]
pub enum ToolFailureLedgerError {
    #[error("failed I/O on tool-failure ledger `{}`", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("failed to serialize tool-failure ledger entry")]
    Serialize(#[from] serde_json::Error),
}

const fn default_schema_version() -> u32 {
    LEDGER_ENTRY_SCHEMA_VERSION
}

/// Single bounded, redacted row persisted as one line in `tool-failures.jsonl`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ToolFailureEntry {
    #[serde(default = "default_schema_version")]
    pub version: u32,
    pub recorded_at_unix_ms: u64,
    pub call_id: String,
    pub task_id: String,
    #[serde(default)]
    pub provider_id: String,
    #[serde(default)]
    pub model_id: String,
    #[serde(default)]
    pub harness_profile: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orchestrator_mode: Option<String>,
    pub route: ToolCallRoute,
    pub wire_tool_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_tool_name: Option<String>,
    pub status: ToolCallStatus,
    #[serde(default)]
    pub error_kind: ToolCallErrorKind,
    #[serde(default)]
    pub v4a_auto_repaired: bool,
    pub fingerprint: String,
    pub signature: String,
    #[serde(default)]
    pub wire_arguments_excerpt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_arguments_excerpt: Option<String>,
    #[serde(default)]
    pub output_excerpt: String,
}

/// Input fields used to construct a redacted [`ToolFailureEntry`].
#[derive(Clone, Copy, Debug)]
pub struct ToolFailureInput<'a> {
    pub recorded_at_unix_ms: u64,
    pub call_id: &'a str,
    pub task_id: &'a str,
    pub provider_id: &'a str,
    pub model_id: &'a str,
    pub harness_profile: &'a str,
    pub orchestrator_mode: Option<&'a str>,
    pub route: ToolCallRoute,
    pub wire_tool_name: &'a str,
    pub client_tool_name: Option<&'a str>,
    pub status: ToolCallStatus,
    pub error_kind: ToolCallErrorKind,
    pub v4a_auto_repaired: bool,
    pub wire_arguments: &'a str,
    pub client_arguments: Option<&'a str>,
    pub output_text: &'a str,
}

/// Normalized signature pair produced by [`fingerprint_tool_failure`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolFailureSignature {
    pub fingerprint: String,
    pub signature: String,
}

// ============================================================================
// 1. Client Tool Failure Classification
// ============================================================================

/// `true` when a CodeMode result envelope reports a runtime script exception.
#[must_use]
pub fn reports_script_failure(text: &str) -> bool {
    let head = text.trim_start();
    head.starts_with("Script failed")
        || head
            .get(..utf8_floor(head, 400))
            .is_some_and(|prefix| prefix.contains("\nScript error:"))
}

/// `true` when an `apply_patch` result payload reports verification or parse failure even if the
/// wire protocol omitted `is_error`.
#[must_use]
pub fn reports_apply_patch_failure(text: &str) -> bool {
    let head = text.trim_start();
    if head.starts_with("apply_patch verification failed:")
        || head.starts_with("apply_patch failed:")
        || head.starts_with("Failed to parse patch")
        || head.starts_with("Invalid patch")
    {
        return true;
    }
    if let Some(rest) = head.strip_prefix("Exit code:") {
        let code_tok = rest.lines().next().unwrap_or_default().trim();
        if !code_tok.is_empty() && code_tok != "0" {
            return true;
        }
    }
    false
}

/// `true` when a client command tool failed before spawning or was rejected by policy
/// (for example `exec_command failed: CreateProcess { message: "Rejected(...)" }`).
#[must_use]
pub fn reports_command_launch_or_rejection(text: &str) -> Option<ToolCallErrorKind> {
    let head = text.trim_start();
    let prefix = head.get(..utf8_floor(head, 600)).unwrap_or(head);
    if prefix.starts_with("exec_command failed:")
        || prefix.starts_with("shell_command failed:")
        || prefix.starts_with("local_shell failed:")
        || prefix.starts_with("write_stdin failed:")
    {
        if prefix.contains("Rejected(")
            || prefix.contains("rejected:")
            || prefix.contains("not permitted")
        {
            return Some(ToolCallErrorKind::SandboxRejected);
        }
        return Some(ToolCallErrorKind::ToolError);
    }
    if reports_script_failure(head)
        && (prefix.contains("CreateProcess { message: \"Rejected(")
            || prefix.contains("rejected: rm -f style commands are not permitted"))
    {
        return Some(ToolCallErrorKind::SandboxRejected);
    }
    None
}

/// `true` when a CodeMode `exec` call returned `Script completed`, yet its entire captured
/// `Output:` block is an unhandled child Python/Shell syntax error or traceback (`< 4 KiB`).
#[must_use]
pub fn reports_silent_orchestrator_subprocess_error(text: &str) -> bool {
    let head = text.trim_start();
    if !head.starts_with("Script completed") {
        return false;
    }
    let Some((_, after_output)) = head.split_once("\nOutput:\n") else {
        return false;
    };
    let body = after_output.trim();
    if body.is_empty() || body.len() > 4_096 {
        return false;
    }
    let python_crash = (body.starts_with("Traceback (most recent call last):")
        || body.starts_with("File \"<stdin>\", line ")
        || body.starts_with("File \"<string>\", line "))
        && body.lines().any(|ln| {
            let t = ln.trim_start();
            t.starts_with("SyntaxError:")
                || t.starts_with("IndentationError:")
                || t.starts_with("TabError:")
                || t.starts_with("NameError:")
                || t.starts_with("TypeError:")
                || t.starts_with("ValueError:")
        });
    if python_crash {
        return true;
    }
    let first_two = body
        .lines()
        .take(2)
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    (body.starts_with("/bin/zsh:")
        || body.starts_with("/bin/sh:")
        || body.starts_with("zsh:")
        || body.starts_with("bash:"))
        && (first_two.contains("syntax error") || first_two.contains("parse error"))
}

/// `true` when output text begins with an unhandled exception header.
#[must_use]
pub fn looks_like_exception(text: &str) -> bool {
    let head = text.get(..utf8_floor(text, 2_000)).unwrap_or(text);
    head.contains("Traceback (most recent call last)")
        || head.lines().take(6).any(|line| {
            let line = line.trim_start();
            line.contains("Error:") || line.contains("Exception:") || line.starts_with("Uncaught ")
        })
}

/// Classifies the outcome of a client tool round-trip from its scrubbed text and wire `is_error`.
#[must_use]
pub fn classify_client_tool_output(
    cleaned_text: &str,
    wire_is_error: bool,
    is_orchestrator: bool,
) -> (ToolCallStatus, Option<ToolCallErrorKind>) {
    if let Some(cmd_kind) = reports_command_launch_or_rejection(cleaned_text) {
        return (ToolCallStatus::Error, Some(cmd_kind));
    }
    if reports_script_failure(cleaned_text) {
        return (
            ToolCallStatus::Error,
            Some(ToolCallErrorKind::ScriptException),
        );
    }
    if reports_apply_patch_failure(cleaned_text) {
        return (ToolCallStatus::Error, Some(ToolCallErrorKind::ToolError));
    }
    if reports_silent_orchestrator_subprocess_error(cleaned_text) {
        return (
            ToolCallStatus::Error,
            Some(ToolCallErrorKind::SubprocessError),
        );
    }
    if wire_is_error {
        let kind = if is_orchestrator && looks_like_exception(cleaned_text) {
            ToolCallErrorKind::ScriptException
        } else {
            ToolCallErrorKind::ToolError
        };
        return (ToolCallStatus::Error, Some(kind));
    }
    (ToolCallStatus::Ok, None)
}

// ============================================================================
// 2. Deterministic Error Fingerprinting & Secret Redaction
// ============================================================================

/// Computes a stable, privacy-safe failure signature masking paths, line numbers, and dynamic ids.
#[must_use]
pub fn fingerprint_tool_failure(
    tool_name: &str,
    error_kind: ToolCallErrorKind,
    v4a_auto_repaired: bool,
    output_text: &str,
) -> ToolFailureSignature {
    let clean_tool = sanitize_slug(tool_name);
    let kind_slug = error_kind_slug(error_kind);
    let raw_sig = extract_core_error_signature(output_text, error_kind, v4a_auto_repaired);
    let signature = clip_utf8(&raw_sig, MAX_SIGNATURE_BYTES).to_owned();
    let fingerprint = format!("{clean_tool}:{kind_slug}:{signature}");
    ToolFailureSignature {
        fingerprint,
        signature,
    }
}

const fn error_kind_slug(kind: ToolCallErrorKind) -> &'static str {
    match kind {
        ToolCallErrorKind::ToolError => "tool_error",
        ToolCallErrorKind::ScriptException => "script_exception",
        ToolCallErrorKind::SubprocessError => "subprocess_error",
        ToolCallErrorKind::SandboxRejected => "sandbox_rejected",
        ToolCallErrorKind::PreflightRejected => "preflight_rejected",
        ToolCallErrorKind::DisabledTool => "disabled_tool",
        ToolCallErrorKind::Unknown => "unknown",
    }
}

fn extract_core_error_signature(
    output_text: &str,
    error_kind: ToolCallErrorKind,
    v4a_auto_repaired: bool,
) -> String {
    let trimmed = output_text.trim();
    if trimmed.is_empty() {
        return error_kind_slug(error_kind).to_owned();
    }

    if let Some(after_patch) = trimmed.strip_prefix("apply_patch verification failed:") {
        let first_line = after_patch.lines().next().unwrap_or_default().trim();
        let base = if first_line.starts_with("Failed to find context ") {
            "apply_patch: Failed to find context '<ctx>'"
        } else if first_line.starts_with("Failed to find expected lines") {
            "apply_patch: Failed to find expected lines"
        } else {
            "apply_patch: verification failed"
        };
        return if v4a_auto_repaired {
            format!("{base} [v4a_repaired]")
        } else {
            base.to_owned()
        };
    }

    if error_kind == ToolCallErrorKind::SandboxRejected
        || trimmed.contains("CreateProcess { message: \"Rejected(")
    {
        if let Some((_, after_rej)) = trimmed.rsplit_once("rejected:") {
            let reason = after_rej
                .trim()
                .trim_end_matches(['"', ')', '}', ' '])
                .lines()
                .next()
                .unwrap_or_default()
                .trim();
            if !reason.is_empty() {
                return format!("Rejected: {}", normalize_dynamic_tokens(reason));
            }
        }
        return "Rejected by caller command policy".to_owned();
    }

    if let Some((_, after_script_err)) = trimmed.split_once("Script error:")
        && let Some(first_err_line) = after_script_err
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
    {
        return normalize_exception_line(first_err_line);
    }

    if error_kind == ToolCallErrorKind::SubprocessError
        && let Some(err_line) = trimmed.lines().map(str::trim).find(|l| {
            l.starts_with("SyntaxError:")
                || l.starts_with("IndentationError:")
                || l.starts_with("TabError:")
                || l.starts_with("NameError:")
                || l.starts_with("TypeError:")
                || l.starts_with("ValueError:")
                || l.contains("syntax error")
                || l.contains("parse error")
        })
    {
        return normalize_exception_line(err_line);
    }

    let first_line = trimmed
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or(trimmed);
    normalize_exception_line(first_line)
}

fn normalize_exception_line(line: &str) -> String {
    if let Some(rest) = line.strip_prefix("ReferenceError:") {
        let msg = rest.trim();
        if let Some(ident) = msg.strip_suffix(" is not defined") {
            let trimmed_ident = ident.trim();
            let known_node_global = matches!(
                trimmed_ident,
                "Buffer"
                    | "require"
                    | "process"
                    | "console"
                    | "fs"
                    | "path"
                    | "__dirname"
                    | "__filename"
                    | "btoa"
                    | "atob"
                    | "fetch"
            );
            if known_node_global {
                return format!("ReferenceError: {trimmed_ident} is not defined");
            }
            return "ReferenceError: <ident> is not defined".to_owned();
        }
    }
    normalize_dynamic_tokens(line)
}

/// Masks filesystem paths, line/column suffixes, and long hex identifiers inside diagnostic text.
fn normalize_dynamic_tokens(raw: &str) -> String {
    let without_line_col = if let Some((before_at_line, _)) = raw.split_once(" at line ") {
        format!("{before_at_line} at <loc>")
    } else if let Some((before_det, _)) = raw.split_once(" (detected at line ") {
        format!("{before_det} (detected at <loc>)")
    } else {
        raw.to_owned()
    };

    let mut out = String::with_capacity(without_line_col.len());
    for word in without_line_col.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        let clean_word = word.trim_matches(['`', '\'', '"', '(', ')', '[', ']', ',', ';']);
        if looks_like_filesystem_path(clean_word) {
            out.push_str("<path>");
        } else if looks_like_hex_or_prefixed_id(clean_word) {
            out.push_str("<id>");
        } else {
            out.push_str(word);
        }
    }
    redact_sensitive_tokens(&out)
}

fn looks_like_filesystem_path(token: &str) -> bool {
    token.starts_with("/Users/")
        || token.starts_with("/home/")
        || token.starts_with("/tmp/")
        || token.starts_with("/private/")
        || token.starts_with("/var/")
        || token.starts_with("C:\\")
        || token.starts_with("D:\\")
        || (token.contains('/')
            && (token.ends_with(".rs")
                || token.ends_with(".py")
                || token.ends_with(".ts")
                || token.ends_with(".tsx")
                || token.ends_with(".js")
                || token.ends_with(".json")))
}

fn looks_like_hex_or_prefixed_id(token: &str) -> bool {
    if token.starts_with("call_") || token.starts_with("resp_") || token.starts_with("toolu_") {
        return true;
    }
    token.len() >= 12 && token.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

/// Redacts secret-shaped tokens (`sk-*`, `ghp_*`, `gho_*`, `AIza*`, `Bearer ...`) before writing
/// excerpts to `tool-failures.jsonl`.
#[must_use]
pub fn redact_sensitive_tokens(input: &str) -> String {
    const SECRET_PREFIXES: [&str; 10] = [
        "sk-",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "AIza",
        "ya29.",
    ];

    let mut current = strip_billing_noise(input);
    current = scrub_terminal_control_noise(&current).into_owned();

    // Mask `Bearer <token>`
    let mut out = String::with_capacity(current.len());
    let mut pos = 0_usize;
    while let Some(tail) = current.get(pos..)
        && !tail.is_empty()
    {
        if let Some(after_bearer) = tail
            .strip_prefix("Bearer ")
            .or_else(|| tail.strip_prefix("bearer "))
        {
            let tok_len = after_bearer
                .bytes()
                .take_while(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+' | b'/')
                })
                .count();
            if tok_len >= 8 {
                out.push_str("Bearer <redacted>");
                pos = pos.saturating_add(7 + tok_len);
                continue;
            }
        }

        let mut matched_prefix: Option<&str> = None;
        for pfx in SECRET_PREFIXES {
            if tail.starts_with(pfx) {
                matched_prefix = Some(pfx);
                break;
            }
        }
        if let Some(pfx) = matched_prefix
            && let Some(after_pfx) = tail.get(pfx.len()..)
        {
            let tok_len = after_pfx
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
                .count();
            if tok_len >= 8 {
                out.push_str(pfx);
                out.push_str("<redacted>");
                pos = pos.saturating_add(pfx.len() + tok_len);
                continue;
            }
        }

        if let Some(ch) = tail.chars().next() {
            out.push(ch);
            pos = pos.saturating_add(ch.len_utf8());
        } else {
            break;
        }
    }
    out
}

// ============================================================================
// 3. Bounded Durable JSONL Failure Ledger (`~/.liftgate/tool-failures.jsonl`)
// ============================================================================

/// Disk write action produced by [`ToolFailureLedger::record`], executable off the async workers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PendingLedgerFlush {
    /// Fast-path single JSONL line append when within record and byte caps.
    AppendLine { path: PathBuf, line: Vec<u8> },
    /// Atomic full-file rewrite after evicting older entries to stay within quota.
    RewriteAll { path: PathBuf, bytes: Vec<u8> },
}

impl PendingLedgerFlush {
    /// Target ledger file path on disk.
    #[must_use]
    pub fn path(&self) -> &Path {
        match self {
            Self::AppendLine { path, .. } | Self::RewriteAll { path, .. } => path.as_path(),
        }
    }

    /// Executes the disk write synchronously with owner-only (`0600`) file permissions.
    pub fn flush(&self) -> Result<(), ToolFailureLedgerError> {
        match self {
            Self::AppendLine { path, line } => append_private_line(path, line),
            Self::RewriteAll { path, bytes } => write_private_bytes_atomic(path, bytes),
        }
    }
}

#[derive(Clone)]
struct StoredFailureRow {
    entry: ToolFailureEntry,
    serialized_line: Vec<u8>,
}

/// Bounded, owner-only JSONL ledger retaining failed tool-call diagnostics across restarts.
pub struct ToolFailureLedger {
    path: Option<PathBuf>,
    limits: ToolFailureLedgerLimits,
    rows: VecDeque<StoredFailureRow>,
    total_bytes: usize,
}

impl ToolFailureLedger {
    /// Loads an existing `tool-failures.jsonl` (if `path` is `Some` and exists), skipping any
    /// malformed lines and compacting in memory to `limits`.
    #[must_use]
    pub fn open(path: Option<PathBuf>, limits: ToolFailureLedgerLimits) -> Self {
        let mut ledger = Self {
            path,
            limits,
            rows: VecDeque::new(),
            total_bytes: 0,
        };
        if limits.max_records == 0 {
            return ledger;
        }
        let Some(ref file_path) = ledger.path else {
            return ledger;
        };
        let Ok(file) = fs::File::open(file_path) else {
            return ledger;
        };
        let max_read = u64::try_from(limits.max_file_bytes)
            .unwrap_or(u64::MAX)
            .saturating_mul(2);
        let reader = BufReader::new(file.take(max_read));
        for line_res in reader.lines() {
            let Ok(line) = line_res else {
                break;
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(entry) = serde_json::from_str::<ToolFailureEntry>(trimmed) else {
                continue;
            };
            let mut serialized = trimmed.as_bytes().to_vec();
            serialized.push(b'\n');
            ledger.total_bytes = ledger.total_bytes.saturating_add(serialized.len());
            ledger.rows.push_back(StoredFailureRow {
                entry,
                serialized_line: serialized,
            });
        }
        let _ = ledger.evict_over_budget();
        ledger
    }

    #[must_use]
    pub const fn is_enabled(&self) -> bool {
        self.limits.max_records > 0
    }

    /// Number of failed calls currently retained in the ledger.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Retained failure entries, newest first.
    #[must_use]
    pub fn entries_newest_first(&self, limit: usize) -> Vec<ToolFailureEntry> {
        self.rows
            .iter()
            .rev()
            .take(limit)
            .map(|r| r.entry.clone())
            .collect()
    }

    /// Aggregates the top recurring failure patterns across all retained entries.
    #[must_use]
    pub fn top_patterns(&self) -> Vec<ToolFailurePattern> {
        if self.limits.top_patterns_limit == 0 || self.rows.is_empty() {
            return Vec::new();
        }
        let mut by_fp: HashMap<&str, ToolFailurePattern> = HashMap::new();
        for row in &self.rows {
            let e = &row.entry;
            let tool_name = e
                .client_tool_name
                .as_deref()
                .unwrap_or(e.wire_tool_name.as_str());
            by_fp
                .entry(e.fingerprint.as_str())
                .and_modify(|pat| {
                    pat.count = pat.count.saturating_add(1);
                    if e.recorded_at_unix_ms >= pat.last_seen_unix_ms {
                        pat.last_seen_unix_ms = e.recorded_at_unix_ms;
                        pat.sample_call_id = Some(e.call_id.clone());
                    }
                })
                .or_insert_with(|| ToolFailurePattern {
                    fingerprint: e.fingerprint.clone(),
                    tool_name: tool_name.to_owned(),
                    error_kind: e.error_kind,
                    signature: e.signature.clone(),
                    count: 1,
                    last_seen_unix_ms: e.recorded_at_unix_ms,
                    sample_call_id: Some(e.call_id.clone()),
                });
        }
        let mut patterns: Vec<ToolFailurePattern> = by_fp.into_values().collect();
        patterns.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then_with(|| b.last_seen_unix_ms.cmp(&a.last_seen_unix_ms))
                .then_with(|| a.fingerprint.cmp(&b.fingerprint))
        });
        patterns.truncate(self.limits.top_patterns_limit);
        patterns
    }

    /// Builds a redacted [`ToolFailureEntry`], inserts it (deduplicating updates to the same
    /// `call_id`), and returns the disk flush operation when a backing file is configured.
    pub fn record(
        &mut self,
        input: ToolFailureInput<'_>,
    ) -> (ToolFailureSignature, Option<PendingLedgerFlush>) {
        let effective_tool = input.client_tool_name.unwrap_or(input.wire_tool_name);
        let sig = fingerprint_tool_failure(
            effective_tool,
            input.error_kind,
            input.v4a_auto_repaired,
            input.output_text,
        );
        if !self.is_enabled() {
            return (sig, None);
        }

        let max_field = self.limits.max_field_bytes;
        let wire_excerpt = clip_and_redact(input.wire_arguments, max_field);
        let client_excerpt = input
            .client_arguments
            .filter(|c| *c != input.wire_arguments)
            .map(|c| clip_and_redact(c, max_field));
        let output_excerpt = clip_and_redact(input.output_text, max_field);

        let entry = ToolFailureEntry {
            version: LEDGER_ENTRY_SCHEMA_VERSION,
            recorded_at_unix_ms: input.recorded_at_unix_ms,
            call_id: clip_utf8(input.call_id, MAX_LABEL_BYTES).to_owned(),
            task_id: clip_utf8(input.task_id, MAX_LABEL_BYTES).to_owned(),
            provider_id: clip_utf8(input.provider_id, MAX_LABEL_BYTES).to_owned(),
            model_id: clip_utf8(input.model_id, MAX_LABEL_BYTES).to_owned(),
            harness_profile: clip_utf8(input.harness_profile, MAX_LABEL_BYTES).to_owned(),
            orchestrator_mode: input
                .orchestrator_mode
                .map(|m| clip_utf8(m, MAX_LABEL_BYTES).to_owned()),
            route: input.route,
            wire_tool_name: clip_utf8(input.wire_tool_name, MAX_LABEL_BYTES).to_owned(),
            client_tool_name: input
                .client_tool_name
                .map(|n| clip_utf8(n, MAX_LABEL_BYTES).to_owned()),
            status: input.status,
            error_kind: input.error_kind,
            v4a_auto_repaired: input.v4a_auto_repaired,
            fingerprint: sig.fingerprint.clone(),
            signature: sig.signature.clone(),
            wire_arguments_excerpt: wire_excerpt,
            client_arguments_excerpt: client_excerpt,
            output_excerpt,
        };

        let Ok(mut serialized) = serde_json::to_vec(&entry) else {
            return (sig, None);
        };
        serialized.push(b'\n');

        let mut replaced_existing = false;
        if let Some(pos) = self
            .rows
            .iter()
            .rposition(|r| r.entry.call_id == entry.call_id)
            && let Some(removed) = self.rows.remove(pos)
        {
            self.total_bytes = self
                .total_bytes
                .saturating_sub(removed.serialized_line.len());
            replaced_existing = true;
        }

        self.total_bytes = self.total_bytes.saturating_add(serialized.len());
        self.rows.push_back(StoredFailureRow {
            entry,
            serialized_line: serialized.clone(),
        });
        let evicted = self.evict_over_budget();

        let flush = self.path.as_ref().map(|path| {
            if replaced_existing || evicted {
                PendingLedgerFlush::RewriteAll {
                    path: path.clone(),
                    bytes: self.serialize_all(),
                }
            } else {
                PendingLedgerFlush::AppendLine {
                    path: path.clone(),
                    line: serialized,
                }
            }
        });
        (sig, flush)
    }

    /// Clears all retained records in memory and returns an atomic truncation flush if backed by disk.
    pub fn clear(&mut self) -> Option<PendingLedgerFlush> {
        self.rows.clear();
        self.total_bytes = 0;
        self.path
            .as_ref()
            .map(|path| PendingLedgerFlush::RewriteAll {
                path: path.clone(),
                bytes: Vec::new(),
            })
    }

    /// Builds an atomic full-file [`PendingLedgerFlush::RewriteAll`] for the current in-memory rows.
    #[must_use]
    pub fn snapshot_flush(&self) -> Option<PendingLedgerFlush> {
        self.path
            .as_ref()
            .map(|path| PendingLedgerFlush::RewriteAll {
                path: path.clone(),
                bytes: self.serialize_all(),
            })
    }

    fn evict_over_budget(&mut self) -> bool {
        let mut evicted = false;
        while self.rows.len() > self.limits.max_records
            || (self.total_bytes > self.limits.max_file_bytes && self.rows.len() > 1)
        {
            let Some(old) = self.rows.pop_front() else {
                break;
            };
            self.total_bytes = self.total_bytes.saturating_sub(old.serialized_line.len());
            evicted = true;
        }
        evicted
    }

    fn serialize_all(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.total_bytes);
        for row in &self.rows {
            out.extend_from_slice(&row.serialized_line);
        }
        out
    }
}

fn clip_and_redact(raw: &str, max_bytes: usize) -> String {
    let redacted = redact_sensitive_tokens(raw);
    if redacted.len() <= max_bytes {
        return redacted;
    }
    let clipped = clip_utf8(&redacted, max_bytes);
    format!("{clipped}…")
}

fn sanitize_slug(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "unknown".to_owned();
    }
    let mut out = String::with_capacity(trimmed.len().min(64));
    for ch in trimmed.chars().take(64) {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    out
}

fn clip_utf8(s: &str, max_bytes: usize) -> &str {
    s.get(..utf8_floor(s, max_bytes)).unwrap_or_default()
}

fn utf8_floor(s: &str, max_bytes: usize) -> usize {
    if s.len() <= max_bytes {
        return s.len();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    end
}

struct TempFileCleanup<'a> {
    path: &'a Path,
    armed: bool,
}

impl Drop for TempFileCleanup<'_> {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(self.path);
        }
    }
}

fn ensure_parent_dir(target: &Path) -> Result<(), ToolFailureLedgerError> {
    if let Some(parent) = target.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|source| ToolFailureLedgerError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    Ok(())
}

fn append_private_line(target: &Path, line: &[u8]) -> Result<(), ToolFailureLedgerError> {
    ensure_parent_dir(target)?;
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(target)
        .map_err(|source| ToolFailureLedgerError::Io {
            path: target.to_path_buf(),
            source,
        })?;
    file.write_all(line)
        .map_err(|source| ToolFailureLedgerError::Io {
            path: target.to_path_buf(),
            source,
        })?;
    Ok(())
}

fn write_private_bytes_atomic(target: &Path, bytes: &[u8]) -> Result<(), ToolFailureLedgerError> {
    ensure_parent_dir(target)?;
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(TOOL_FAILURES_FILE_NAME);
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}", Uuid::new_v4().simple()));

    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }

    let mut guard = TempFileCleanup {
        path: &tmp_path,
        armed: true,
    };
    let mut file = opts
        .open(&tmp_path)
        .map_err(|source| ToolFailureLedgerError::Io {
            path: tmp_path.clone(),
            source,
        })?;
    file.write_all(bytes)
        .map_err(|source| ToolFailureLedgerError::Io {
            path: tmp_path.clone(),
            source,
        })?;
    file.sync_all()
        .map_err(|source| ToolFailureLedgerError::Io {
            path: tmp_path.clone(),
            source,
        })?;
    drop(file);

    fs::rename(&tmp_path, target).map_err(|source| ToolFailureLedgerError::Io {
        path: target.to_path_buf(),
        source,
    })?;
    guard.armed = false;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_historical_failure_corpus_without_false_positives_on_file_reads() {
        // 1. Sandbox rejection on direct `exec_command` (`call_27334e2d2592`)
        let cmd_rej = "exec_command failed: CreateProcess { message: \"Rejected(\\\"`/bin/zsh -lc 'rm -f /tmp/test'` rejected: rm -f style commands are not permitted. Use a safer approach\\\")\" }";
        assert_eq!(
            classify_client_tool_output(cmd_rej, false, false),
            (
                ToolCallStatus::Error,
                Some(ToolCallErrorKind::SandboxRejected)
            )
        );

        // 2. Sandbox rejection thrown inside CodeMode `exec` (`call_fd8b7d11ba73`)
        let exec_rej = "Script failed\nWall time 0.0 seconds\nOutput:\n\nScript error:\nexec_command failed: CreateProcess { message: \"Rejected(\\\"`/bin/zsh -lc 'rm -rf target'` rejected: rm -f style commands are not permitted. Use a safer approach\\\")\" }";
        assert_eq!(
            classify_client_tool_output(exec_rej, false, true),
            (
                ToolCallStatus::Error,
                Some(ToolCallErrorKind::SandboxRejected)
            )
        );

        // 3. Silent Python syntax crash inside `Script completed` (`call_524192ca2d16` / `call_5874bccce253`)
        let silent_py = "Script completed\nWall time 0.1 seconds\nOutput:\n\n  File \"<stdin>\", line 13\n    print(\"\n          ^\nSyntaxError: unterminated string literal (detected at line 13)\n";
        assert_eq!(
            classify_client_tool_output(silent_py, false, true),
            (
                ToolCallStatus::Error,
                Some(ToolCallErrorKind::SubprocessError)
            )
        );

        // 4. Normal `Script completed` reading source code mentioning `SyntaxError:` stays `Ok`
        let normal_read = "Script completed\nWall time 0.1 seconds\nOutput:\n\n=== parser.rs ===\n// Handles SyntaxError: Unexpected identifier in V8\nfn main() {}\n";
        assert_eq!(
            classify_client_tool_output(normal_read, false, true),
            (ToolCallStatus::Ok, None)
        );
    }

    #[test]
    fn fingerprints_normalize_paths_lines_and_vars_and_redact_secrets() {
        let s1 = fingerprint_tool_failure(
            "exec",
            ToolCallErrorKind::ScriptException,
            false,
            "Script failed\nOutput:\nScript error:\nReferenceError: i is not defined\n    at exec_main.mjs:22:34",
        );
        let s2 = fingerprint_tool_failure(
            "exec",
            ToolCallErrorKind::ScriptException,
            false,
            "Script failed\nOutput:\nScript error:\nReferenceError: matches is not defined\n    at exec_main.mjs:9:10",
        );
        assert_eq!(s1.fingerprint, s2.fingerprint);
        assert_eq!(s1.signature, "ReferenceError: <ident> is not defined");

        // Known Node globals stay distinct from arbitrary Bash loop variables.
        let s_buf = fingerprint_tool_failure(
            "exec",
            ToolCallErrorKind::ScriptException,
            false,
            "Script failed\nOutput:\nScript error:\nReferenceError: Buffer is not defined",
        );
        assert_eq!(s_buf.signature, "ReferenceError: Buffer is not defined");

        let s_patch = fingerprint_tool_failure(
            "apply_patch",
            ToolCallErrorKind::ToolError,
            true,
            "apply_patch verification failed: Failed to find context 'def do_test_query_scroll():' in /Users/demo/repo/test.py",
        );
        assert_eq!(
            s_patch.signature,
            "apply_patch: Failed to find context '<ctx>' [v4a_repaired]"
        );

        let redacted = redact_sensitive_tokens(
            "Authorization: Bearer sk-live1234567890abcdef and gho_9876543210abcdef",
        );
        assert!(!redacted.contains("live1234567890abcdef"));
        assert!(!redacted.contains("9876543210abcdef"));
        assert!(redacted.contains("Bearer <redacted>"));
        assert!(redacted.contains("gho_<redacted>"));
    }

    #[test]
    fn ledger_persists_reloads_deduplicates_and_compacts_atomically() {
        let dir =
            std::env::temp_dir().join(format!("lg-failure-ledger-{}", Uuid::new_v4().simple()));
        let path = dir.join(TOOL_FAILURES_FILE_NAME);
        let limits = ToolFailureLedgerLimits {
            max_records: 3,
            max_file_bytes: 64 * 1024,
            max_field_bytes: 256,
            top_patterns_limit: 5,
        };

        let mut ledger = ToolFailureLedger::open(Some(path.clone()), limits);
        for idx in 0..4_u64 {
            let cid = format!("call_{idx}");
            let (_, flush) = ledger.record(ToolFailureInput {
                recorded_at_unix_ms: 1_000 + idx,
                call_id: &cid,
                task_id: "resp_test",
                provider_id: "agy",
                model_id: "gemini-4-carbon-high",
                harness_profile: "codex",
                orchestrator_mode: Some("codex_exec"),
                route: ToolCallRoute::ClientRoundtrip,
                wire_tool_name: "mcp_lg_exec",
                client_tool_name: Some("exec"),
                status: ToolCallStatus::Error,
                error_kind: ToolCallErrorKind::ScriptException,
                v4a_auto_repaired: false,
                wire_arguments: "{\"code\":\"await tools.update_plan({toolSummary:'x'})\",\"token\":\"sk-secret1234567890\"}",
                client_arguments: None,
                output_text: "Script failed\nOutput:\nScript error:\nfailed to parse function arguments: unknown field `toolSummary` at line 1 column 14",
            });
            if let Some(f) = flush {
                f.flush().expect("flush in temp dir must succeed");
            }
        }
        assert_eq!(ledger.len(), 3);

        let reopened = ToolFailureLedger::open(Some(path.clone()), limits);
        assert_eq!(reopened.len(), 3);
        let patterns = reopened.top_patterns();
        assert_eq!(patterns.len(), 1);
        assert_eq!(patterns.first().map(|p| p.count), Some(3));
        let entries = reopened.entries_newest_first(10);
        assert_eq!(entries.first().map(|e| e.call_id.as_str()), Some("call_3"));
        assert!(
            entries
                .iter()
                .all(|e| !e.wire_arguments_excerpt.contains("secret1234567890"))
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
