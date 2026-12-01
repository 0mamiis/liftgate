//! Cordis YAML patch generator for DeepSeek Harness (`@deepseek-ai/dsh-llm-pi-ai/provider` and
//! `agent-default-model`).

use crate::HarnessSyncParams;
use crate::dsh::{
    DSH_DEFAULT_MAX_OUTPUT_TOKENS, DSH_EPHEMERAL_API_KEY_ENV, DSH_MANAGED_BEGIN_MARKER,
    DSH_MANAGED_END_MARKER, DSH_PROVIDER_ID, DSH_PROVIDER_ROW_ID,
};
use crate::pi::pi_model_supports_images;
use crate::strip_agy_provider_prefix;
use crate::yaml_edit::yaml_quote_scalar;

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

    let mut out = String::with_capacity(1024);
    out.push_str(DSH_MANAGED_BEGIN_MARKER);
    out.push('\n');
    out.push_str("- insert:\n");
    out.push_str(&format!("    - id: {DSH_PROVIDER_ROW_ID}\n"));
    out.push_str("      name: '@deepseek-ai/dsh-llm-pi-ai/provider'\n");
    out.push_str("      config:\n");
    out.push_str(&format!(
        "        provider: {}\n",
        yaml_quote_scalar(DSH_PROVIDER_ID)
    ));
    out.push_str("        displayName: Liftgate\n");
    out.push_str(&format!(
        "        apiKeyEnv: {}\n",
        yaml_quote_scalar(api_key_ref)
    ));
    out.push_str("        api: openai-responses\n");
    out.push_str(&format!(
        "        baseURL: {}\n",
        yaml_quote_scalar(&base_v1)
    ));
    out.push_str("        compat:\n");
    out.push_str("          supportsStore: false\n");
    out.push_str("          supportsDeveloperRole: true\n");
    out.push_str("          supportsReasoningEffort: true\n");
    out.push_str("          supportsMaxOutputTokens: true\n");
    out.push_str("        models:\n");
    for (id, name, context_window) in params.gateway_models() {
        out.push_str(&format!("          - id: {}\n", yaml_quote_scalar(id)));
        out.push_str(&format!("            name: {}\n", yaml_quote_scalar(name)));
        out.push_str(&format!("            contextWindow: {}\n", context_window));
        out.push_str(&format!(
            "            maxTokens: {DSH_DEFAULT_MAX_OUTPUT_TOKENS}\n"
        ));
        out.push_str("            input:\n");
        out.push_str("              - text\n");
        if pi_model_supports_images(id) {
            out.push_str("              - image\n");
        }
        out.push_str("            reasoningEfforts:\n");
        out.push_str("              low: low\n");
        out.push_str("              medium: medium\n");
        out.push_str("              high: high\n");
    }

    out.push_str("- id: agent-default-model\n");
    out.push_str("  config:\n");
    out.push_str(&format!(
        "    provider: {}\n",
        yaml_quote_scalar(DSH_PROVIDER_ID)
    ));
    out.push_str(&format!("    model: {}\n", yaml_quote_scalar(primary)));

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
