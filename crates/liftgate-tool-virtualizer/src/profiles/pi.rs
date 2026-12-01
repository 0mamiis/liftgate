//! Zero-cost [`HarnessToolProfile`] specialized for Pi (`pi` / `@earendil-works/pi-coding-agent`).
//!
//! Models Pi's tool and QuickJS Code Mode architecture:
//! - Tier 0: `codemode` (`tools.<name>(args)`, `ALL_TOOLS`, `searchTools()`, `describeTool()`,
//!   `text()`, `image()`, `exit()`, `store()`/`load()`, `// @options:` first-line pragma) and
//!   `tool_search` when active;
//! - Tier 1: Built-in coding loop tools (`bash` / `powershell`, `read`, `edit`, `write`, `grep`,
//!   `find`, `ls`);
//! - Tier 2: `@earendil-works/pi-mcp` `mcp__<server>__<tool>` families (`ns__<server>`) and
//!   multi-action extension families;
//! - Safe `edit` passthrough: Pi's `edit` uses `{ path, edits: [{ oldText, newText }] }` rather
//!   than V4A hunks, so `v4a_patch_contract` leaves `edit` untouched.

use std::borrow::Cow;
use std::collections::HashMap;

use liftgate_types::{
    canonical::CanonicalToolSpec,
    session_key::{
        McpOrchestratorContract, is_code_mode_orchestrator_tool, is_pi_codemode_orchestrator_tool,
    },
};

use crate::{
    profile::{
        HarnessToolProfile, ToolPlacement, V4aPatchContract, count_fallback_prefix_stems,
        normalize_namespace_slug, split_mcp_server_and_action,
    },
    schema::{apply_patch_input_schema, freeform_custom_input_schema, pi_codemode_input_schema},
};

/// Zero-sized compile-time profile optimized for Pi (`pi`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PiToolProfile;

const _: () = assert!(
    std::mem::size_of::<PiToolProfile>() == 0,
    "PiToolProfile must remain a zero-sized type"
);

impl HarnessToolProfile for PiToolProfile {
    const ID: &'static str = "pi";

    type Prepass = HashMap<String, usize>;

    fn build_prepass(self, tools: &[CanonicalToolSpec]) -> Self::Prepass {
        count_fallback_prefix_stems(tools)
    }

    fn classify_tool<'a>(
        self,
        spec: &'a CanonicalToolSpec,
        fallback_stem_counts: &HashMap<String, usize>,
    ) -> ToolPlacement<'a> {
        let name = spec.name.as_str();

        if is_pi_codemode_orchestrator_tool(spec) || is_code_mode_orchestrator_tool(spec) {
            return ToolPlacement::Orchestrator {
                custom_unwrap_key: None,
            };
        }

        match name {
            "bash" | "powershell" => return ToolPlacement::CoreDirect { rank: 0 },
            "read" => return ToolPlacement::CoreDirect { rank: 1 },
            "edit" | "apply_patch" => return ToolPlacement::CoreDirect { rank: 2 },
            "write" => return ToolPlacement::CoreDirect { rank: 3 },
            "grep" | "find" | "ls" => return ToolPlacement::CoreDirect { rank: 4 },
            "tool_search" => return ToolPlacement::CoreDirect { rank: 5 },
            _ => {}
        }

        if let Some(after_mcp) = name.strip_prefix("mcp__")
            && let Some((ns_raw, action_raw)) = split_mcp_server_and_action(after_mcp)
        {
            return ToolPlacement::Namespaced {
                namespace: normalize_namespace_slug(ns_raw),
                action: Cow::Borrowed(action_raw),
            };
        }

        if let Some((ns_raw, action_raw)) = name.split_once('.')
            && !ns_raw.is_empty()
            && !action_raw.is_empty()
        {
            return ToolPlacement::Namespaced {
                namespace: normalize_namespace_slug(ns_raw),
                action: Cow::Borrowed(action_raw),
            };
        }

        if let Some((stem, action_raw)) = name.split_once('_')
            && stem.len() >= 2
            && !action_raw.is_empty()
        {
            let key = stem.to_ascii_lowercase();
            if fallback_stem_counts.get(&key).copied().unwrap_or(0) >= 3 {
                return ToolPlacement::Namespaced {
                    namespace: Cow::Owned(key),
                    action: Cow::Borrowed(name),
                };
            }
        }

        ToolPlacement::Standalone { backfill_rank: 16 }
    }

    fn orchestrator_prompt_contract<'a>(
        self,
        spec: &CanonicalToolSpec,
        mcp_name: &'a str,
        _has_folded_tools: bool,
        client_tools: &[CanonicalToolSpec],
    ) -> Option<McpOrchestratorContract<'a>> {
        if !is_pi_codemode_orchestrator_tool(spec) {
            return None;
        }
        let has_direct_workspace_tools = client_tools.iter().any(|t| {
            matches!(
                t.name.as_str(),
                "read" | "bash" | "powershell" | "edit" | "write"
            )
        });
        Some(McpOrchestratorContract::PiCodemode {
            mcp_name,
            only_mode: !has_direct_workspace_tools,
        })
    }

    fn custom_tool_mcp_bridge(self, spec: &CanonicalToolSpec) -> (&'static str, serde_json::Value) {
        if is_pi_codemode_orchestrator_tool(spec) {
            return ("code", pi_codemode_input_schema());
        }
        if matches!(
            self.v4a_patch_contract(spec),
            Some(V4aPatchContract::CustomFreeform)
        ) {
            return ("patch", apply_patch_input_schema());
        }
        ("input", freeform_custom_input_schema())
    }
}
