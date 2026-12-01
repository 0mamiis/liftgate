//! Cordis YAML patch generator for DeepSeek Harness (`@deepseek-ai/dsh-llm-pi-ai/provider` and
//! `agent-default-model`).

use std::collections::HashSet;

use liftgate_types::model::context_limits;

use crate::HarnessSyncParams;
use crate::dsh::{
    DSH_DEFAULT_MAX_OUTPUT_TOKENS, DSH_EPHEMERAL_API_KEY_ENV, DSH_MANAGED_BEGIN_MARKER,
    DSH_MANAGED_END_MARKER, DSH_PERSISTENT_API_KEY_REF, DSH_PROVIDER_ID, DSH_PROVIDER_ROW_ID,
};
use crate::pi::pi_model_supports_images;
use crate::strip_agy_provider_prefix;
use crate::yaml_edit::yaml_quote_scalar;

struct DshModelEntry {
    id: String,
    name: String,
    context_window: u64,
    supports_images: bool,
}

fn collect_dsh_models(params: &HarnessSyncParams) -> Vec<DshModelEntry> {
    let primary = strip_agy_provider_prefix(&params.primary_model);
    let fast = strip_agy_provider_prefix(&params.fast_model);

    let mut seen: HashSet<String> = HashSet::new();
    let mut models: Vec<DshModelEntry> = Vec::new();

    for dm in &params.discovered_models {
        let mid = strip_agy_provider_prefix(&dm.id);
        if mid.is_empty() || !seen.insert(mid.to_owned()) {
            continue;
        }
        let (ctx_win, _) = dm.context_limits();
        models.push(DshModelEntry {
            id: mid.to_owned(),
            name: if dm.display_name.is_empty() {
                mid.to_owned()
            } else {
                dm.display_name.clone()
            },
            context_window: ctx_win,
            supports_images: pi_model_supports_images(mid),
        });
    }

    for fallback_id in [primary, fast] {
        if !fallback_id.is_empty() && seen.insert(fallback_id.to_owned()) {
            let (ctx_win, _) = context_limits(fallback_id);
            models.push(DshModelEntry {
                id: fallback_id.to_owned(),
                name: fallback_id.to_owned(),
                context_window: ctx_win,
                supports_images: pi_model_supports_images(fallback_id),
            });
        }
    }

    models
}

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
    let models = collect_dsh_models(params);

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
    for m in &models {
        out.push_str(&format!("          - id: {}\n", yaml_quote_scalar(&m.id)));
        out.push_str(&format!(
            "            name: {}\n",
            yaml_quote_scalar(&m.name)
        ));
        out.push_str(&format!(
            "            contextWindow: {}\n",
            m.context_window
        ));
        out.push_str(&format!(
            "            maxTokens: {DSH_DEFAULT_MAX_OUTPUT_TOKENS}\n"
        ));
        out.push_str("            input:\n");
        out.push_str("              - text\n");
        if m.supports_images {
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
        out.push_str("- id: tool-registry-native\n");
        out.push_str("  disabled: true\n");
        out.push_str("- id: tool-registry-ptc\n");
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

/// Builds the persistent Cordis patch block written by `lg config dsh`.
#[must_use]
pub fn build_dsh_persistent_patch_block(
    params: &HarnessSyncParams,
    enable_ptc_code_mode: bool,
) -> String {
    render_dsh_managed_patch_block(params, DSH_PERSISTENT_API_KEY_REF, enable_ptc_code_mode)
}
