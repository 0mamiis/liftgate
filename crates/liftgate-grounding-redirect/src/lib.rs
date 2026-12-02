//! Allowlisted non-following `HEAD` resolver for Google Search grounding redirect URLs.
//!
//! Grounded Google Search turns on `agy acp` and Gemini emit opaque redirect URLs under
//! [`VERTEX_GROUNDING_REDIRECT_PREFIX`] (`302 Found` with a `Location` header). Downstream
//! harnesses such as Claude Code's `WebFetch` reject cross-host redirects, breaking
//! `WebSearch` -> `WebFetch` workflows.
//!
//! This crate resolves **only** allowlisted grounding redirect tokens via a bounded `HEAD`
//! request (`redirect: manual`), reading only the `Location` response header and never
//! connecting to or fetching the destination site.

#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use liftgate_http_transport::transport::{DefaultHttpTransport, HttpRequestSpec, HttpSseTransport};
use liftgate_types::config::ProxyUrl;
use tokio::task::JoinSet;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// Exact allowlisted prefix for Google Search grounding redirect URLs.
pub const VERTEX_GROUNDING_REDIRECT_PREFIX: &str =
    "https://vertexaisearch.cloud.google.com/grounding-api-redirect/";

const MAX_REDIRECT_TOKEN_BYTES: usize = 2048;
const MAX_RESOLVED_URL_BYTES: usize = 4096;
const MAX_CACHE_ENTRIES: usize = 1024;
const MAX_RESOLVES_PER_TURN: usize = 16;
const MAX_CONCURRENT_PROBES: usize = 6;
const PROBE_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const PROBE_TOTAL_TIMEOUT: Duration = Duration::from_secs(4);

const _: () = assert!(
    PROBE_TOTAL_TIMEOUT.as_millis() >= PROBE_CONNECT_TIMEOUT.as_millis(),
    "total probe timeout must cover connect timeout"
);
const _: () = assert!(
    MAX_RESOLVED_URL_BYTES > MAX_REDIRECT_TOKEN_BYTES,
    "resolved URL limit must exceed redirect token limit"
);

#[derive(Default)]
struct BoundedRedirectCache {
    entries: HashMap<String, String>,
    order: VecDeque<String>,
}

impl BoundedRedirectCache {
    fn get(&self, redirect_url: &str) -> Option<String> {
        self.entries.get(redirect_url).cloned()
    }

    fn insert(&mut self, redirect_url: String, resolved_url: String) {
        if let Some(existing) = self.entries.get_mut(&redirect_url) {
            *existing = resolved_url;
            return;
        }
        while self.entries.len() >= MAX_CACHE_ENTRIES {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.entries.remove(&oldest);
        }
        self.order.push_back(redirect_url.clone());
        self.entries.insert(redirect_url, resolved_url);
    }
}

/// Shared, bounded `Location`-only resolver for Google Search grounding redirect URLs.
pub struct GroundingRedirectResolver<T: HttpSseTransport = DefaultHttpTransport> {
    transport: T,
    allowed_prefix: Arc<str>,
    cache: Mutex<BoundedRedirectCache>,
}

impl Default for GroundingRedirectResolver<DefaultHttpTransport> {
    fn default() -> Self {
        Self::new()
    }
}

impl GroundingRedirectResolver<DefaultHttpTransport> {
    /// Creates a production resolver restricted strictly to [`VERTEX_GROUNDING_REDIRECT_PREFIX`].
    #[must_use]
    pub fn new() -> Self {
        Self::with_transport(DefaultHttpTransport)
    }

    /// Creates a resolver bound to a loopback test prefix (`http://127.0.0.1:<port>/grounding-api-redirect/`).
    #[doc(hidden)]
    #[must_use]
    pub fn with_loopback_prefix_for_testing(allowed_prefix: impl Into<Arc<str>>) -> Self {
        Self::with_allowed_prefix_for_testing(DefaultHttpTransport, allowed_prefix)
    }
}

impl<T: HttpSseTransport + Clone> GroundingRedirectResolver<T> {
    /// Creates a resolver restricted strictly to [`VERTEX_GROUNDING_REDIRECT_PREFIX`] over `transport`.
    #[must_use]
    pub fn with_transport(transport: T) -> Self {
        Self {
            transport,
            allowed_prefix: Arc::from(VERTEX_GROUNDING_REDIRECT_PREFIX),
            cache: Mutex::new(BoundedRedirectCache::default()),
        }
    }

    /// Creates a resolver bound to a loopback test prefix (`http://127.0.0.1:<port>/grounding-api-redirect/`).
    #[doc(hidden)]
    #[must_use]
    pub fn with_allowed_prefix_for_testing(
        transport: T,
        allowed_prefix: impl Into<Arc<str>>,
    ) -> Self {
        Self {
            transport,
            allowed_prefix: allowed_prefix.into(),
            cache: Mutex::new(BoundedRedirectCache::default()),
        }
    }

    /// Starts a per-turn streaming rewriter using `proxy` and `force_direct_proxy` for uncached probes.
    #[must_use]
    pub fn rewriter(
        self: &Arc<Self>,
        proxy: Option<ProxyUrl>,
        force_direct_proxy: bool,
    ) -> StreamingGroundingRewriter<T> {
        StreamingGroundingRewriter {
            resolver: Arc::clone(self),
            proxy,
            force_direct_proxy,
            tail_buf: String::new(),
            turn_outcomes: HashMap::new(),
            probes_used: 0,
        }
    }

    fn lookup_cached(&self, redirect_url: &str) -> Option<String> {
        self.cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(redirect_url)
    }

    fn store_cached(&self, redirect_url: String, resolved_url: String) {
        self.cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(redirect_url, resolved_url);
    }
}

/// Incremental per-turn stream rewriter that holds only incomplete trailing redirect tokens
/// while passing ordinary prose through with zero latency.
pub struct StreamingGroundingRewriter<T: HttpSseTransport = DefaultHttpTransport> {
    resolver: Arc<GroundingRedirectResolver<T>>,
    proxy: Option<ProxyUrl>,
    force_direct_proxy: bool,
    tail_buf: String,
    turn_outcomes: HashMap<String, Option<String>>,
    probes_used: usize,
}

impl<T: HttpSseTransport + Clone> StreamingGroundingRewriter<T> {
    /// Returns `true` when an incomplete candidate URL suffix is buffered awaiting more tokens.
    #[must_use]
    pub fn has_pending_tail(&self) -> bool {
        !self.tail_buf.is_empty()
    }

    /// Processes a streamed text delta, resolving any completed grounding redirect URLs inside it
    /// and holding back only an unfinished trailing candidate URL.
    pub async fn push_chunk<'a>(
        &mut self,
        chunk: &'a str,
        deadline: Instant,
        cancel: &CancellationToken,
    ) -> Cow<'a, str> {
        if chunk.is_empty() {
            return Cow::Borrowed("");
        }
        let prefix = self.resolver.allowed_prefix.as_ref();
        if self.tail_buf.is_empty() {
            let (ready, tail) = split_ready_and_tail(chunk, prefix);
            if tail.is_empty() && !ready.contains(prefix) {
                return Cow::Borrowed(chunk);
            }
            self.tail_buf.push_str(tail);
            debug_assert!(self.tail_buf.len() <= prefix.len() + MAX_REDIRECT_TOKEN_BYTES);
            if ready.is_empty() {
                return Cow::Borrowed("");
            }
            return match self.rewrite_ready_segment(ready, deadline, cancel).await {
                Cow::Borrowed(_) => Cow::Owned(ready.to_owned()),
                Cow::Owned(rewritten) => Cow::Owned(rewritten),
            };
        }

        let mut combined = std::mem::take(&mut self.tail_buf);
        combined.push_str(chunk);
        let (ready, tail) = split_ready_and_tail(&combined, prefix);
        self.tail_buf.push_str(tail);
        debug_assert!(self.tail_buf.len() <= prefix.len() + MAX_REDIRECT_TOKEN_BYTES);
        if ready.is_empty() {
            return Cow::Borrowed("");
        }
        let rewritten = self
            .rewrite_ready_segment(ready, deadline, cancel)
            .await
            .into_owned();
        Cow::Owned(rewritten)
    }

    /// Flushes and resolves any buffered trailing candidate at a tool or end-of-turn boundary.
    pub async fn finish(&mut self, deadline: Instant, cancel: &CancellationToken) -> String {
        if self.tail_buf.is_empty() {
            return String::new();
        }
        let remaining = std::mem::take(&mut self.tail_buf);
        self.rewrite_ready_segment(&remaining, deadline, cancel)
            .await
            .into_owned()
    }

    async fn rewrite_ready_segment<'a>(
        &mut self,
        ready: &'a str,
        deadline: Instant,
        cancel: &CancellationToken,
    ) -> Cow<'a, str> {
        let prefix = self.resolver.allowed_prefix.as_ref();
        let spans = collect_redirect_spans(ready, prefix);
        if spans.is_empty() {
            return Cow::Borrowed(ready);
        }

        let mut to_probe = Vec::new();
        let mut queued = HashSet::new();
        for &(start, end) in &spans {
            let Some(url) = ready.get(start..end) else {
                continue;
            };
            if self.turn_outcomes.contains_key(url) {
                continue;
            }
            if let Some(cached) = self.resolver.lookup_cached(url) {
                self.turn_outcomes.insert(url.to_owned(), Some(cached));
                continue;
            }
            if self.probes_used.saturating_add(to_probe.len()) < MAX_RESOLVES_PER_TURN
                && queued.insert(url.to_owned())
            {
                to_probe.push(url.to_owned());
            }
        }

        if !to_probe.is_empty() {
            self.probes_used = self.probes_used.saturating_add(to_probe.len());
            let resolved_batch = self.probe_batch(to_probe, deadline, cancel).await;
            for (redirect_url, maybe_target) in resolved_batch {
                if let Some(ref target) = maybe_target {
                    self.resolver
                        .store_cached(redirect_url.clone(), target.clone());
                }
                self.turn_outcomes.insert(redirect_url, maybe_target);
            }
        }

        let mut any_changed = false;
        for &(start, end) in &spans {
            if let Some(url) = ready.get(start..end)
                && self
                    .turn_outcomes
                    .get(url)
                    .and_then(Option::as_ref)
                    .is_some()
            {
                any_changed = true;
                break;
            }
        }
        if !any_changed {
            return Cow::Borrowed(ready);
        }

        let mut out = String::with_capacity(ready.len());
        let mut cursor = 0usize;
        for (start, end) in spans {
            if let Some(before) = ready.get(cursor..start) {
                out.push_str(before);
            }
            if let Some(url) = ready.get(start..end) {
                if let Some(Some(resolved)) = self.turn_outcomes.get(url) {
                    out.push_str(resolved);
                } else {
                    out.push_str(url);
                }
            }
            cursor = end;
        }
        if let Some(rest) = ready.get(cursor..) {
            out.push_str(rest);
        }
        Cow::Owned(out)
    }

    async fn probe_batch(
        &self,
        urls: Vec<String>,
        deadline: Instant,
        parent_cancel: &CancellationToken,
    ) -> Vec<(String, Option<String>)> {
        let batch_cancel = CancellationToken::new();
        let _batch_guard = batch_cancel.clone().drop_guard();
        let mut join_set = JoinSet::new();
        let mut iter = urls.into_iter();
        let mut results = Vec::new();

        let spawn_one = |set: &mut JoinSet<(String, Option<String>)>,
                         url: String,
                         transport: T,
                         allowed_prefix: Arc<str>,
                         proxy: Option<ProxyUrl>,
                         force_direct_proxy: bool,
                         child_cancel: CancellationToken| {
            set.spawn(async move {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return (url, None);
                }
                let req = HttpRequestSpec {
                    method: "HEAD",
                    url: url.clone(),
                    headers: Vec::new(),
                    body: None,
                    proxy,
                    force_direct_proxy,
                    connect_timeout: PROBE_CONNECT_TIMEOUT.min(remaining),
                    total_timeout: PROBE_TOTAL_TIMEOUT.min(remaining),
                };
                let head_res = tokio::select! {
                    biased;
                    () = child_cancel.cancelled() => return (url, None),
                    res = transport.send_head(req) => res,
                };
                match head_res {
                    Ok(resp) if matches!(resp.status, 301 | 302 | 303 | 307 | 308) => {
                        let resolved = resp
                            .location
                            .as_deref()
                            .and_then(|loc| sanitize_resolved_location(loc, &allowed_prefix));
                        (url, resolved)
                    }
                    Ok(_) => (url, None),
                    Err(err) => {
                        tracing::debug!(
                            redirect_url = %url,
                            ?err,
                            "grounding redirect HEAD probe failed; retaining original redirect URL"
                        );
                        (url, None)
                    }
                }
            });
        };

        for _ in 0..MAX_CONCURRENT_PROBES {
            let Some(next_url) = iter.next() else {
                break;
            };
            spawn_one(
                &mut join_set,
                next_url,
                self.resolver.transport.clone(),
                Arc::clone(&self.resolver.allowed_prefix),
                self.proxy.clone(),
                self.force_direct_proxy,
                batch_cancel.clone(),
            );
        }

        while !join_set.is_empty() {
            let next_done = tokio::select! {
                biased;
                () = parent_cancel.cancelled() => {
                    batch_cancel.cancel();
                    return results;
                }
                joined = join_set.join_next() => joined,
            };
            let Some(joined) = next_done else {
                break;
            };
            if let Ok(pair) = joined {
                results.push(pair);
            }
            if let Some(next_url) = iter.next() {
                spawn_one(
                    &mut join_set,
                    next_url,
                    self.resolver.transport.clone(),
                    Arc::clone(&self.resolver.allowed_prefix),
                    self.proxy.clone(),
                    self.force_direct_proxy,
                    batch_cancel.clone(),
                );
            }
        }
        results
    }
}

fn is_redirect_token_byte(b: u8) -> bool {
    matches!(
        b,
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'=' | b'%'
    )
}

fn is_valid_predecessor_byte(b: u8) -> bool {
    matches!(b, b'(' | b'<' | b' ' | b'\t' | b'\n' | b'\r' | b'"' | b'\'')
}

fn split_ready_and_tail<'a>(input: &'a str, prefix: &str) -> (&'a str, &'a str) {
    if prefix.is_empty() || input.is_empty() {
        return (input, "");
    }

    // 1. Check whether the last occurrence of `prefix` reaches the end of `input` with only
    //    valid token bytes (still potentially streaming more Base64 token characters).
    if let Some(last_start) = input.rfind(prefix) {
        let pre_ok = last_start == 0
            || input
                .as_bytes()
                .get(last_start.saturating_sub(1))
                .copied()
                .is_some_and(is_valid_predecessor_byte);
        let after_idx = last_start.saturating_add(prefix.len());
        if pre_ok
            && let Some(after_prefix) = input.get(after_idx..)
            && after_prefix.len() <= MAX_REDIRECT_TOKEN_BYTES
            && after_prefix.bytes().all(is_redirect_token_byte)
            && let Some(pair) = input.split_at_checked(last_start)
        {
            return pair;
        }
    }

    // 2. Otherwise check whether `input` ends with a partial prefix of `prefix` (1..prefix.len()).
    let max_partial = prefix.len().saturating_sub(1).min(input.len());
    let scan_start = input.len().saturating_sub(max_partial);
    for cand in scan_start..input.len() {
        let pre_ok = cand == 0
            || input
                .as_bytes()
                .get(cand.saturating_sub(1))
                .copied()
                .is_some_and(is_valid_predecessor_byte);
        if pre_ok
            && let Some(tail) = input.get(cand..)
            && prefix.starts_with(tail)
            && let Some(pair) = input.split_at_checked(cand)
        {
            return pair;
        }
    }

    (input, "")
}

fn collect_redirect_spans(text: &str, prefix: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    if prefix.is_empty() {
        return spans;
    }
    let mut offset = 0usize;
    while let Some(rem) = text.get(offset..) {
        let Some(rel) = rem.find(prefix) else {
            break;
        };
        let start = offset.saturating_add(rel);
        let after_prefix_idx = start.saturating_add(prefix.len());
        let pre_ok = start == 0
            || text
                .as_bytes()
                .get(start.saturating_sub(1))
                .copied()
                .is_some_and(is_valid_predecessor_byte);
        let Some(after_prefix) = text.get(after_prefix_idx..) else {
            break;
        };
        let token_len = after_prefix
            .bytes()
            .take_while(|&b| is_redirect_token_byte(b))
            .count();
        let followed_by_path = after_prefix.as_bytes().get(token_len) == Some(&b'/');
        if pre_ok && (1..=MAX_REDIRECT_TOKEN_BYTES).contains(&token_len) && !followed_by_path {
            let end = after_prefix_idx.saturating_add(token_len);
            spans.push((start, end));
            offset = end;
        } else {
            offset = after_prefix_idx;
        }
    }
    spans
}

fn sanitize_resolved_location(raw: &str, disallowed_prefix: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_RESOLVED_URL_BYTES {
        return None;
    }
    if trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let (scheme, after_scheme) = if let Some(rest) = strip_ascii_case_prefix(trimmed, "https://") {
        ("https://", rest)
    } else {
        ("http://", strip_ascii_case_prefix(trimmed, "http://")?)
    };

    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let authority = after_scheme.get(..authority_end)?;
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let host = extract_host(authority)?;
    if !is_public_target_host(host) {
        return None;
    }

    let mut normalized = String::with_capacity(trimmed.len().saturating_add(8));
    normalized.push_str(scheme);
    for ch in after_scheme.chars() {
        match ch {
            ' ' => normalized.push_str("%20"),
            '(' => normalized.push_str("%28"),
            ')' => normalized.push_str("%29"),
            '<' => normalized.push_str("%3C"),
            '>' => normalized.push_str("%3E"),
            c => normalized.push(c),
        }
        if normalized.len() > MAX_RESOLVED_URL_BYTES {
            return None;
        }
    }
    if normalized.starts_with(VERTEX_GROUNDING_REDIRECT_PREFIX)
        || (!disallowed_prefix.is_empty() && normalized.starts_with(disallowed_prefix))
    {
        return None;
    }
    Some(normalized)
}

fn strip_ascii_case_prefix<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.get(..prefix.len())?;
    if head.eq_ignore_ascii_case(prefix) {
        s.get(prefix.len()..)
    } else {
        None
    }
}

fn extract_host(authority: &str) -> Option<&str> {
    if let Some(bracketed) = authority.strip_prefix('[') {
        let (ipv6, after) = bracketed.split_once(']')?;
        if !after.is_empty() && !after.starts_with(':') {
            return None;
        }
        (!ipv6.is_empty()).then_some(ipv6)
    } else {
        let host = match authority.rsplit_once(':') {
            Some((h, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => h,
            Some(_) => return None,
            None => authority,
        };
        (!host.is_empty()).then_some(host)
    }
}

fn is_public_target_host(host: &str) -> bool {
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    if lower.is_empty() || lower == "localhost" || lower.ends_with(".localhost") {
        return false;
    }
    if let Ok(ip) = lower.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => is_public_ipv4(v4),
            IpAddr::V6(v6) => is_public_ipv6(v6),
        };
    }
    true
}

fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    !ip.is_private()
        && !ip.is_loopback()
        && !ip.is_link_local()
        && !ip.is_broadcast()
        && !ip.is_documentation()
        && !ip.is_unspecified()
        && !ip.is_multicast()
        // Carrier-grade NAT 100.64.0.0/10
        && !(octets[0] == 100 && (octets[1] & 0xc0) == 64)
}

fn is_public_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return is_public_ipv4(mapped);
    }
    let segs = ip.segments();
    !ip.is_loopback()
        && !ip.is_unspecified()
        && !ip.is_multicast()
        // Unique-local fc00::/7
        && (segs[0] & 0xfe00) != 0xfc00
        // Link-local fe80::/10
        && (segs[0] & 0xffc0) != 0xfe80
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use liftgate_http_transport::{
        error::PlatformApiError,
        transport::{HttpHeadResponse, HttpJsonResponse, HttpSseStream},
    };

    use super::*;

    #[derive(Clone)]
    struct MockRedirectTransport {
        calls: Arc<AtomicUsize>,
        table: Arc<HashMap<String, HttpHeadResponse>>,
    }

    impl HttpSseTransport for MockRedirectTransport {
        async fn open_sse(&self, _req: HttpRequestSpec) -> Result<HttpSseStream, PlatformApiError> {
            Err(PlatformApiError::Protocol {
                message: "unexpected SSE call".to_owned(),
            })
        }

        async fn send_buffered(
            &self,
            _req: HttpRequestSpec,
        ) -> Result<HttpJsonResponse, PlatformApiError> {
            Err(PlatformApiError::Protocol {
                message: "unexpected buffered call".to_owned(),
            })
        }

        async fn send_head(
            &self,
            req: HttpRequestSpec,
        ) -> Result<HttpHeadResponse, PlatformApiError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            assert_eq!(req.method, "HEAD");
            assert!(
                req.url.starts_with(VERTEX_GROUNDING_REDIRECT_PREFIX),
                "resolver must never probe non-allowlisted URL: {}",
                req.url
            );
            self.table
                .get(&req.url)
                .cloned()
                .ok_or_else(|| PlatformApiError::NotFound {
                    status: 404,
                    message: "not found".to_owned(),
                })
        }
    }

    #[tokio::test]
    async fn unwraps_split_stream_redirects_caches_duplicates_and_encodes_parens() {
        let calls = Arc::new(AtomicUsize::new(0));
        let u1 = format!("{VERTEX_GROUNDING_REDIRECT_PREFIX}AUZIYQ_tok1==");
        let u2 = format!("{VERTEX_GROUNDING_REDIRECT_PREFIX}AUZIYQ_tok2=");
        let mut table = HashMap::new();
        table.insert(
            u1.clone(),
            HttpHeadResponse {
                status: 302,
                location: Some("https://doc.rust-lang.org/edition-guide/rust-2024/".to_owned()),
                retry_after_ms: None,
            },
        );
        table.insert(
            u2.clone(),
            HttpHeadResponse {
                status: 302,
                location: Some(
                    "https://en.wikipedia.org/wiki/Rust_(programming_language)".to_owned(),
                ),
                retry_after_ms: None,
            },
        );
        let resolver = Arc::new(GroundingRedirectResolver::with_transport(
            MockRedirectTransport {
                calls: Arc::clone(&calls),
                table: Arc::new(table),
            },
        ));

        let cancel = CancellationToken::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut rewriter = resolver.rewriter(None, false);

        // Split right across both prefix and token boundaries, plus an untouchable normal URL.
        let chunks = [
            "Summary ([Guide](https://vertexaisearch.cloud.goog",
            "le.com/grounding-api-redirect/AUZIYQ_tok",
            "1==)) and [Other](https://example.org/keep?u=https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQ_tok1==).\n\nSources:\n- [Guide](",
            &u1,
            ")\n- [Wiki](https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQ_tok2=",
        ];

        let mut out = String::new();
        for c in chunks {
            out.push_str(&rewriter.push_chunk(c, deadline, &cancel).await);
        }
        out.push_str(&rewriter.finish(deadline, &cancel).await);
        out.push(')');

        assert_eq!(
            out,
            concat!(
                "Summary ([Guide](https://doc.rust-lang.org/edition-guide/rust-2024/)) ",
                "and [Other](https://example.org/keep?u=https://vertexaisearch.cloud.google.com/grounding-api-redirect/AUZIYQ_tok1==).\n\n",
                "Sources:\n",
                "- [Guide](https://doc.rust-lang.org/edition-guide/rust-2024/)\n",
                "- [Wiki](https://en.wikipedia.org/wiki/Rust_%28programming_language%29)"
            )
        );
        // `u1` appeared twice (inline + Sources) and must only be probed once.
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        // A second turn hits the shared cache in 0 network probes.
        let mut turn2 = resolver.rewriter(None, false);
        let turn2_in = format!("[Guide]({u1})");
        let cached = turn2.push_chunk(&turn2_in, deadline, &cancel).await;
        assert_eq!(
            cached,
            "[Guide](https://doc.rust-lang.org/edition-guide/rust-2024/)"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn rejects_unsafe_redirect_targets_and_falls_back_gracefully() {
        let calls = Arc::new(AtomicUsize::new(0));
        let bad_local = format!("{VERTEX_GROUNDING_REDIRECT_PREFIX}LOCAL==");
        let bad_scheme = format!("{VERTEX_GROUNDING_REDIRECT_PREFIX}JS==");
        let missing = format!("{VERTEX_GROUNDING_REDIRECT_PREFIX}MISSING==");
        let mut table = HashMap::new();
        table.insert(
            bad_local.clone(),
            HttpHeadResponse {
                status: 302,
                location: Some("http://127.0.0.1:8787/api/telemetry/snapshot".to_owned()),
                retry_after_ms: None,
            },
        );
        table.insert(
            bad_scheme.clone(),
            HttpHeadResponse {
                status: 302,
                location: Some("javascript:alert(1)".to_owned()),
                retry_after_ms: None,
            },
        );
        let resolver = Arc::new(GroundingRedirectResolver::with_transport(
            MockRedirectTransport {
                calls,
                table: Arc::new(table),
            },
        ));
        let cancel = CancellationToken::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut rewriter = resolver.rewriter(None, false);
        let input = format!("[A]({bad_local}) [B]({bad_scheme}) [C]({missing})");
        let actual = rewriter.push_chunk(&input, deadline, &cancel).await;
        assert_eq!(actual, input);
    }
}
