//! Single-source Pi (`pi`) `providers.agy` data model matching `ModelsConfigSchema` and
//! `pi.registerProvider("agy", ...)`.

use std::collections::HashSet;
use std::path::PathBuf;

use liftgate_types::model::context_limits;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::HarnessSyncParams;
use crate::error::HarnessError;
use crate::pi::{
    PI_DEFAULT_MAX_OUTPUT_TOKENS, PI_EPHEMERAL_API_KEY_ENV, PI_LOCAL_EXTENSION_FILENAME,
    PI_MANAGED_EXTENSION_SENTINEL, PI_PROVIDER_ID,
};
use crate::strip_agy_provider_prefix;

const PI_EXTENSION_EXPORT_HEAD: &str = "export default function liftgateAgyProvider(pi: { registerProvider(name: string, config: Record<string, unknown>): void }): void {";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PiProviderConfig {
    pub name: String,
    pub base_url: String,
    pub api_key: String,
    pub api: String,
    pub auth_header: bool,
    pub compat: PiCompatConfig,
    pub models: Vec<PiModelConfig>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PiCompatConfig {
    pub supports_store: bool,
    pub supports_developer_role: bool,
    pub supports_reasoning_effort: bool,
    pub supports_max_output_tokens: bool,
    pub session_affinity_format: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PiModelConfig {
    pub id: String,
    pub name: String,
    pub api: String,
    pub reasoning: bool,
    pub input: Vec<String>,
    pub cost: PiCostConfig,
    pub context_window: u64,
    pub max_tokens: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PiCostConfig {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

/// Heuristic checking whether a model identifier accepts multimodal image inputs in Pi.
#[must_use]
pub fn pi_model_supports_images(model_id: &str) -> bool {
    let lower = model_id.to_ascii_lowercase();
    !lower.contains("gpt-oss") && !lower.contains("deepseek-r1")
}

fn build_pi_model_entry(model_id: &str, display_name: &str, context_window: u64) -> PiModelConfig {
    let mut input = vec!["text".to_owned()];
    if pi_model_supports_images(model_id) {
        input.push("image".to_owned());
    }
    PiModelConfig {
        id: model_id.to_owned(),
        name: if display_name.is_empty() {
            model_id.to_owned()
        } else {
            display_name.to_owned()
        },
        api: "openai-responses".to_owned(),
        reasoning: true,
        input,
        cost: PiCostConfig {
            input: 0,
            output: 0,
            cache_read: 0,
            cache_write: 0,
        },
        context_window,
        max_tokens: PI_DEFAULT_MAX_OUTPUT_TOKENS,
    }
}

pub(crate) fn build_pi_provider_struct(
    params: &HarnessSyncParams,
    api_key_override: Option<&str>,
) -> PiProviderConfig {
    let base_v1 = format!("{}/v1", params.gateway_base_url.trim_end_matches('/'));
    let primary = strip_agy_provider_prefix(&params.primary_model);
    let fast = strip_agy_provider_prefix(&params.fast_model);

    let mut seen: HashSet<String> = HashSet::new();
    let mut models: Vec<PiModelConfig> = Vec::new();

    for dm in &params.discovered_models {
        let mid = strip_agy_provider_prefix(&dm.id);
        if mid.is_empty() || !seen.insert(mid.to_owned()) {
            continue;
        }
        let (ctx_win, _) = dm.context_limits();
        models.push(build_pi_model_entry(mid, &dm.display_name, ctx_win));
    }

    for fallback_id in [primary, fast] {
        if !fallback_id.is_empty() && seen.insert(fallback_id.to_owned()) {
            let (ctx_win, _) = context_limits(fallback_id);
            models.push(build_pi_model_entry(fallback_id, fallback_id, ctx_win));
        }
    }

    PiProviderConfig {
        name: "Liftgate".to_owned(),
        base_url: base_v1,
        api_key: api_key_override.map_or_else(|| params.api_key.clone(), str::to_owned),
        api: "openai-responses".to_owned(),
        auth_header: true,
        compat: PiCompatConfig {
            supports_store: false,
            supports_developer_role: true,
            supports_reasoning_effort: true,
            supports_max_output_tokens: true,
            session_affinity_format: "openai".to_owned(),
        },
        models,
    }
}

/// Serializes Pi's `providers.agy` block as JSON matching `https://pi.dev/schemas/models.schema.json`.
pub fn build_pi_provider_json(
    params: &HarnessSyncParams,
    api_key_override: Option<&str>,
) -> Result<Value, HarnessError> {
    let provider = build_pi_provider_struct(params, api_key_override);
    serde_json::to_value(provider).map_err(|source| HarnessError::Json {
        path: PathBuf::from(PI_LOCAL_EXTENSION_FILENAME),
        source,
    })
}

/// Generates a self-contained TypeScript extension registering `agy` via `pi.registerProvider(...)`.
///
/// When `ephemeral` is `true` (`lg pi`), uses `"$LIFTGATE_PI_API_KEY"` interpolation so secrets
/// never touch temporary files on disk.
pub fn build_pi_provider_extension_ts(
    params: &HarnessSyncParams,
    ephemeral: bool,
) -> Result<String, HarnessError> {
    let key_expr = ephemeral.then(|| format!("${PI_EPHEMERAL_API_KEY_ENV}"));
    let provider_val = build_pi_provider_json(params, key_expr.as_deref())?;
    let json_pretty =
        serde_json::to_string_pretty(&provider_val).map_err(|source| HarnessError::Json {
            path: PathBuf::from(PI_LOCAL_EXTENSION_FILENAME),
            source,
        })?;
    let provider_id_lit =
        serde_json::to_string(PI_PROVIDER_ID).unwrap_or_else(|_| "\"agy\"".to_owned());
    let mut out = String::with_capacity(json_pretty.len() + 256);
    out.push_str(PI_MANAGED_EXTENSION_SENTINEL);
    out.push('\n');
    out.push_str(PI_EXTENSION_EXPORT_HEAD);
    out.push_str("\n  pi.registerProvider(");
    out.push_str(&provider_id_lit);
    out.push_str(", ");
    for (idx, line) in json_pretty.lines().enumerate() {
        if idx > 0 {
            out.push_str("\n  ");
        }
        out.push_str(line);
    }
    out.push_str(");\n}\n");
    Ok(out)
}
