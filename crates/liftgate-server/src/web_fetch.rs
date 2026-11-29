/// Outcome reported by the provider for a hosted URL fetch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebFetchOutcome {
    /// Original provider result, including PDF sources, citations or an upstream error.
    Provider {
        url: String,
        content: serde_json::Value,
    },
    Success {
        url: String,
        title: Option<String>,
        media_type: String,
        content: String,
    },
    Error {
        url: String,
        error_code: &'static str,
        message: String,
    },
}

impl WebFetchOutcome {
    pub(crate) fn url(&self) -> &str {
        match self {
            Self::Success { url, .. } | Self::Error { url, .. } | Self::Provider { url, .. } => url,
        }
    }

    pub(crate) fn is_success(&self) -> bool {
        match self {
            Self::Success { .. } => true,
            Self::Error { .. } => false,
            Self::Provider { content, .. } => {
                content.get("type").and_then(serde_json::Value::as_str) == Some("web_fetch_result")
            }
        }
    }
}
