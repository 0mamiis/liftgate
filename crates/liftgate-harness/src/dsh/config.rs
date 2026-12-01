//! Structure-preserving DeepSeek Harness (`dsh`) `cordis.patch.yml` and `.credentials.yaml` sync.

use std::fs;
use std::path::{Path, PathBuf};

use crate::HarnessSyncParams;
use crate::dsh::provider::build_dsh_persistent_patch_block;
use crate::dsh::{
    DSH_LOCAL_PATCH_REL_PATH, DSH_MANAGED_BEGIN_MARKER, DSH_MANAGED_END_MARKER,
    DSH_PERSISTENT_API_KEY_REF, DSH_PROVIDER_ID, DSH_PROVIDER_ROW_ID,
};
use crate::error::HarnessError;
use crate::fs_util::{
    backup_once_if_exists, canonicalize_clean, read_optional_utf8_file, resolve_base_dir,
    user_home_dir, write_file_atomic,
};
use crate::ledger::{ledger_key_for_path, read_config_sync_ledger, write_config_sync_ledger};
use crate::yaml_edit::{ensure_lf, unquote_yaml_scalar, yaml_quote_scalar};

/// Resolved filesystem paths for DeepSeek Harness (`dsh`) configuration sync and inspection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DshResolvedPaths {
    /// Cordis patch file (`$DSH_HOME/cordis.patch.yml` globally, or `<dir>/.dsh/liftgate.patch.yml` locally).
    pub config_path: PathBuf,
    /// Owner-only `0600` credentials document (`$DSH_HOME/.credentials.yaml`) when `global == true`.
    pub credentials_path: Option<PathBuf>,
}

/// Resolves `$DSH_HOME` honoring `DSH_HOME` (`~/.dsh` by default).
pub fn resolve_dsh_home_dir() -> Result<PathBuf, HarnessError> {
    if let Some(raw) = std::env::var_os("DSH_HOME").filter(|s| !s.is_empty()) {
        let s = raw.to_string_lossy();
        if s == "~" {
            return user_home_dir();
        }
        if let Some(rest) = s.strip_prefix("~/").or_else(|| s.strip_prefix("~\\")) {
            return Ok(user_home_dir()?.join(rest));
        }
        return Ok(canonicalize_clean(Path::new(&raw)));
    }
    Ok(user_home_dir()?.join(".dsh"))
}

/// Resolves DeepSeek Harness's active Cordis patch and credentials paths.
pub fn resolve_dsh_paths(
    global: bool,
    project_dir: Option<&Path>,
) -> Result<DshResolvedPaths, HarnessError> {
    if global {
        let home = resolve_dsh_home_dir()?;
        Ok(DshResolvedPaths {
            config_path: home.join("cordis.patch.yml"),
            credentials_path: Some(home.join(".credentials.yaml")),
        })
    } else {
        let base = resolve_base_dir(project_dir)?;
        Ok(DshResolvedPaths {
            config_path: base.join(DSH_LOCAL_PATCH_REL_PATH),
            credentials_path: None,
        })
    }
}

/// Checks whether a Cordis patch file contains Liftgate's managed `llm-pi-ai-liftgate` block.
#[must_use]
pub fn has_liftgate_managed_dsh_patch(patch_text: &str) -> bool {
    patch_text.contains(DSH_MANAGED_BEGIN_MARKER) || patch_text.contains(DSH_PROVIDER_ROW_ID)
}

/// Extracts `<provider>/<model>` from `- id: agent-default-model` inside a Cordis YAML patch.
#[must_use]
pub fn inspect_dsh_default_model(patch_text: &str) -> Option<String> {
    let normalized = ensure_lf(patch_text);
    let mut in_default_model = false;
    let mut provider: Option<String> = None;
    let mut model: Option<String> = None;

    for line in normalized.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("- id:") {
            let row_id = unquote_yaml_scalar(rest.trim());
            in_default_model = row_id == "agent-default-model";
            if in_default_model {
                provider = None;
                model = None;
            }
            continue;
        }
        if !line.starts_with(' ') && !trimmed.is_empty() && !trimmed.starts_with('#') {
            in_default_model = false;
        }
        if in_default_model {
            if let Some(rhs) = trimmed.strip_prefix("provider:") {
                let val = unquote_yaml_scalar(rhs.trim());
                if !val.is_empty() {
                    provider = Some(val);
                }
            } else if let Some(rhs) = trimmed.strip_prefix("model:") {
                let val = unquote_yaml_scalar(rhs.trim());
                if !val.is_empty() {
                    model = Some(val);
                }
            }
        }
    }

    let m = model?;
    match provider {
        Some(p) => Some(format!("{p}/{m}")),
        None => Some(m),
    }
}

fn merge_dsh_patch_text(existing: &str, managed_block: &str) -> String {
    let norm = ensure_lf(existing);
    if let Some(start_idx) = norm.find(DSH_MANAGED_BEGIN_MARKER)
        && let Some(rel_end) = norm
            .get(start_idx..)
            .and_then(|s| s.find(DSH_MANAGED_END_MARKER))
    {
        let end_after_marker = start_idx + rel_end + DSH_MANAGED_END_MARKER.len();
        let end_idx = if norm
            .get(end_after_marker..)
            .is_some_and(|s| s.starts_with('\n'))
        {
            end_after_marker + 1
        } else {
            end_after_marker
        };
        let before = norm.get(..start_idx).unwrap_or_default();
        let after = norm.get(end_idx..).unwrap_or_default();
        let mut out = String::with_capacity(before.len() + managed_block.len() + after.len() + 2);
        out.push_str(before);
        if !before.is_empty() && !before.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(managed_block);
        out.push_str(after);
        return out;
    }

    let trimmed = norm.trim_end();
    if trimmed.is_empty() {
        managed_block.to_owned()
    } else {
        format!("{trimmed}\n\n{managed_block}")
    }
}

fn strip_dsh_managed_block(existing: &str) -> (String, bool) {
    let norm = ensure_lf(existing);
    let Some(start_idx) = norm.find(DSH_MANAGED_BEGIN_MARKER) else {
        return (norm, false);
    };
    let Some(rel_end) = norm
        .get(start_idx..)
        .and_then(|s| s.find(DSH_MANAGED_END_MARKER))
    else {
        return (norm, false);
    };
    let end_after_marker = start_idx + rel_end + DSH_MANAGED_END_MARKER.len();
    let end_idx = if norm
        .get(end_after_marker..)
        .is_some_and(|s| s.starts_with('\n'))
    {
        end_after_marker + 1
    } else {
        end_after_marker
    };
    let before = norm.get(..start_idx).unwrap_or_default().trim_end();
    let after = norm
        .get(end_idx..)
        .unwrap_or_default()
        .trim_start_matches('\n');
    let combined = match (before.is_empty(), after.is_empty()) {
        (true, true) => String::new(),
        (false, true) => format!("{before}\n"),
        (true, false) => after.to_owned(),
        (false, false) => format!("{before}\n\n{after}"),
    };
    (combined, true)
}

/// Upserts `LIFTGATE_API_KEY` inside a version-1 `$DSH_HOME/.credentials.yaml` document while
/// preserving existing comments, `records:`, and sibling `refs:` entries.
fn merge_dsh_credentials_yaml(existing: &str, key_ref: &str, api_key: &str) -> String {
    let norm = ensure_lf(existing);
    let quoted_val = yaml_quote_scalar(api_key);
    let entry_line = format!("  {key_ref}: {quoted_val}");

    if norm.trim().is_empty()
        || norm
            .lines()
            .all(|l| l.trim().is_empty() || l.trim_start().starts_with('#'))
    {
        let mut out = norm.trim_end().to_owned();
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str("version: 1\nrefs:\n");
        out.push_str(&entry_line);
        out.push('\n');
        return out;
    }

    let mut lines: Vec<String> = norm.lines().map(str::to_owned).collect();
    let has_version = lines
        .iter()
        .any(|l| l.trim_start().starts_with("version:") && !l.starts_with(' '));
    if !has_version {
        // Pre-release flat layout migration matching `@deepseek-ai/dsh-credentials-local`:
        // nest top-level entries under `version: 1` + `refs:`.
        let mut migrated = Vec::with_capacity(lines.len() + 3);
        migrated.push("version: 1".to_owned());
        migrated.push("refs:".to_owned());
        let mut replaced = false;
        let target_prefix = format!("{key_ref}:");
        for l in lines {
            let trimmed = l.trim_start();
            if !l.starts_with(' ') && trimmed.starts_with(&target_prefix) {
                migrated.push(entry_line.clone());
                replaced = true;
            } else if l.trim().is_empty() {
                migrated.push(String::new());
            } else {
                migrated.push(format!("  {l}"));
            }
        }
        if !replaced {
            migrated.push(entry_line);
        }
        let mut joined = migrated.join("\n");
        joined.push('\n');
        return joined;
    }

    let mut refs_header_idx: Option<usize> = None;
    let mut refs_end_idx = lines.len();
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if refs_header_idx.is_none() {
            if !line.starts_with(' ') && (trimmed == "refs:" || trimmed.starts_with("refs: #")) {
                refs_header_idx = Some(idx);
            }
        } else if !line.starts_with(' ') && !trimmed.is_empty() && !trimmed.starts_with('#') {
            refs_end_idx = idx;
            break;
        }
    }

    let target_prefix = format!("{key_ref}:");
    if let Some(hdr_idx) = refs_header_idx {
        for idx in (hdr_idx + 1)..refs_end_idx {
            if let Some(existing_line) = lines.get_mut(idx) {
                let trimmed = existing_line.trim_start();
                if existing_line.starts_with("  ")
                    && !existing_line.starts_with("    ")
                    && trimmed.starts_with(&target_prefix)
                {
                    *existing_line = entry_line;
                    let mut joined = lines.join("\n");
                    joined.push('\n');
                    return joined;
                }
            }
        }
        lines.insert(refs_end_idx, entry_line);
    } else {
        lines.push("refs:".to_owned());
        lines.push(entry_line);
    }

    let mut joined = lines.join("\n");
    joined.push('\n');
    joined
}

/// Writes or updates DeepSeek Harness's configuration without an external ledger path.
pub fn write_or_update_dsh_config(
    paths: &DshResolvedPaths,
    global: bool,
    params: &HarnessSyncParams,
    enable_ptc_code_mode: bool,
    print_only: bool,
) -> Result<String, HarnessError> {
    write_or_update_dsh_config_with_ledger(
        None,
        paths,
        global,
        params,
        enable_ptc_code_mode,
        print_only,
    )
}

/// Non-destructively writes or updates DeepSeek Harness's Cordis patch and `0600` credentials store.
pub fn write_or_update_dsh_config_with_ledger(
    ledger_path: Option<&Path>,
    paths: &DshResolvedPaths,
    global: bool,
    params: &HarnessSyncParams,
    enable_ptc_code_mode: bool,
    print_only: bool,
) -> Result<String, HarnessError> {
    let (patch_existed, existing_patch) = read_optional_utf8_file(&paths.config_path)?;

    let ledger_key = ledger_key_for_path(&paths.config_path);
    let mut ledger = match ledger_path {
        Some(lp) => read_config_sync_ledger(lp)?,
        None => Default::default(),
    };
    let is_first_record = !ledger.dsh.contains_key(&ledger_key);
    let mut record = ledger.dsh.remove(&ledger_key).unwrap_or_default();
    if is_first_record {
        record.global = global;
        record.patch_existed_before_sync = patch_existed;
        record.previous_patch_text = patch_existed.then(|| existing_patch.clone());
    }

    let managed_block = build_dsh_persistent_patch_block(params, enable_ptc_code_mode);
    let merged_patch = merge_dsh_patch_text(&existing_patch, &managed_block);
    if !print_only {
        backup_once_if_exists(&paths.config_path)?;
        write_file_atomic(&paths.config_path, merged_patch.as_bytes(), false)?;
    }

    if let Some(ref creds_path) = paths.credentials_path {
        let (creds_existed, existing_creds) = read_optional_utf8_file(creds_path)?;
        if is_first_record {
            record.credentials_existed_before_sync = creds_existed;
            record.previous_credentials_text = creds_existed.then(|| existing_creds.clone());
        }
        let merged_creds = merge_dsh_credentials_yaml(
            &existing_creds,
            DSH_PERSISTENT_API_KEY_REF,
            &params.api_key,
        );
        if !print_only {
            backup_once_if_exists(creds_path)?;
            // `@deepseek-ai/dsh-credentials-local` enforces `0600` (`GROUP_OTHER_BITS == 0`) on POSIX.
            write_file_atomic(creds_path, merged_creds.as_bytes(), true)?;
        }
    }

    if !print_only && let Some(lp) = ledger_path {
        ledger.dsh.insert(ledger_key, record);
        write_config_sync_ledger(lp, &ledger)?;
    }
    Ok(merged_patch)
}

/// Removes Liftgate's managed DeepSeek Harness configuration without an external ledger path.
pub fn uninstall_dsh_config(paths: &DshResolvedPaths) -> Result<bool, HarnessError> {
    uninstall_dsh_config_with_ledger(None, paths)
}

/// Restores DeepSeek Harness's Cordis patch and `0600` credentials store using `ledger_path`.
pub fn uninstall_dsh_config_with_ledger(
    ledger_path: Option<&Path>,
    paths: &DshResolvedPaths,
) -> Result<bool, HarnessError> {
    let ledger_key = ledger_key_for_path(&paths.config_path);
    let mut ledger = match ledger_path {
        Some(lp) => read_config_sync_ledger(lp)?,
        None => Default::default(),
    };
    let record_opt = ledger.dsh.remove(&ledger_key);
    let mut changed = false;

    if paths.config_path.is_file() {
        let (_, current_patch) = read_optional_utf8_file(&paths.config_path)?;
        let (stripped, stripped_any) = strip_dsh_managed_block(&current_patch);
        if stripped_any {
            changed = true;
            if stripped.trim().is_empty()
                && record_opt
                    .as_ref()
                    .is_none_or(|r| !r.patch_existed_before_sync)
            {
                fs::remove_file(&paths.config_path).map_err(|source| HarnessError::Io {
                    path: paths.config_path.clone(),
                    source,
                })?;
            } else {
                write_file_atomic(&paths.config_path, stripped.as_bytes(), false)?;
            }
        }
    }

    if let Some(ref creds_path) = paths.credentials_path
        && creds_path.is_file()
        && let Some(ref rec) = record_opt
    {
        if !rec.credentials_existed_before_sync {
            fs::remove_file(creds_path).map_err(|source| HarnessError::Io {
                path: creds_path.clone(),
                source,
            })?;
            changed = true;
        } else if let Some(ref prev_creds) = rec.previous_credentials_text {
            write_file_atomic(creds_path, prev_creds.as_bytes(), true)?;
            changed = true;
        }
    }

    if let Some(lp) = ledger_path
        && record_opt.is_some()
    {
        write_config_sync_ledger(lp, &ledger)?;
    }
    let _ = DSH_PROVIDER_ID;
    Ok(changed)
}
