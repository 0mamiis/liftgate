//! Cordis YAML patch generator for DeepSeek Harness (`@deepseek-ai/dsh-llm-pi-ai` and
//! `agent-default-model`).

use serde_json::{Value, json};

use crate::HarnessSyncParams;
use crate::dsh::{
    DSH_DEFAULT_MAX_OUTPUT_TOKENS, DSH_EPHEMERAL_API_KEY_ENV, DSH_MANAGED_BEGIN_MARKER,
    DSH_MANAGED_END_MARKER, DSH_PROVIDER_ID, DSH_PROVIDER_ROW_ID,
};
use crate::pi::pi_model_supports_images;
use crate::strip_agy_provider_prefix;
use crate::yaml_edit::render_json_entry_as_yaml;

/// Renders the sentinel-delimited Cordis YAML patch block registering Liftgate's provider row,
/// `agent-default-model`, and optional PTC `run_code` registry toggle.
#[must_use]
pub fn render_dsh_managed_patch_block(
    params: &HarnessSyncParams,
    api_key_ref: &str,
    enable_ptc_code_mode: bool,
) -> String {
    let base_v1 = format!("{}/v1", params.gateway_base_url.trim_end_matches('/'));
    let primary = strip_agy_provider_prefix(&params.primary_model);

    let models: Vec<Value> = params
        .gateway_models()
        .map(|(id, name, context_window)| {
            let input: &[&str] = if pi_model_supports_images(id) {
                &["text", "image"]
            } else {
                &["text"]
            };
            json!({
                "id": id,
                "name": name,
                "contextWindow": context_window,
                "maxTokens": DSH_DEFAULT_MAX_OUTPUT_TOKENS,
                "input": input,
                "reasoningEfforts": {"low": "low", "medium": "medium", "high": "high"},
            })
        })
        .collect();
    let provider = json!({
        "displayName": "Liftgate",
        "apiKeyEnv": api_key_ref,
        "api": "openai-responses",
        "baseURL": base_v1,
        "models": models,
    });
    // Published DSH profiles mount a single pi-ai adapter. Cordis replaces its config
    // for the scope of this overlay, leaving the underlying configuration layers intact.
    let mut out = format!(
        "{DSH_MANAGED_BEGIN_MARKER}\n- id: {DSH_PROVIDER_ROW_ID}\n  name: '@deepseek-ai/dsh-llm-pi-ai'\n"
    );
    out.push_str(&render_json_entry_as_yaml(
        "config",
        &json!({"providers": {(DSH_PROVIDER_ID): provider}}),
        2,
        2,
    ));
    out.push_str("- id: agent-default-model\n");
    out.push_str(&render_json_entry_as_yaml(
        "config",
        &json!({"provider": DSH_PROVIDER_ID, "model": primary}),
        2,
        2,
    ));

    if enable_ptc_code_mode {
        out.push_str("- id: tool-executor-native\n");
        out.push_str("  disabled: true\n");
        out.push_str("- id: tool-executor-ptc\n");
        out.push_str("  disabled: false\n");
    }

    out.push_str(DSH_MANAGED_END_MARKER);
    out.push('\n');
    out
}

/// Builds the ephemeral `--patch` Cordis overlay YAML used by `lg dsh`.
#[must_use]
pub fn build_dsh_ephemeral_overlay_yaml(
    params: &HarnessSyncParams,
    enable_ptc_code_mode: bool,
) -> String {
    render_dsh_managed_patch_block(params, DSH_EPHEMERAL_API_KEY_ENV, enable_ptc_code_mode)
}
