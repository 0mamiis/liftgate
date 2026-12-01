//! Structure-preserving DeepSeek Harness (`dsh`) `cordis.patch.yml` and `.credentials.yaml` sync.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::HarnessSyncParams;
use crate::dsh::{
    DSH_EPHEMERAL_API_KEY_ENV, DSH_LOCAL_PATCH_REL_PATH, DSH_MANAGED_BEGIN_MARKER,
    DSH_MANAGED_END_MARKER, DSH_PERSISTENT_API_KEY_REF, DSH_PROVIDER_ROW_ID,
    render_dsh_managed_patch_block,
};
use crate::error::HarnessError;
use crate::fs_util::{
    backup_once_if_exists, canonicalize_clean, read_optional_utf8_file, resolve_base_dir,
    user_home_dir, write_file_atomic,
};
use crate::ledger::{
    DshCredentialRecord, ledger_key_for_path, read_config_sync_ledger, write_config_sync_ledger,
};
use crate::yaml_edit::{
    YamlDocument, YamlScalar, YamlTopSection, ensure_lf, parse_mapping_section,
    parse_yaml_document, render_and_validate_yaml_document, revert_yaml_2level_scalars,
    split_yaml_key_and_rhs, strip_yaml_inline_comment, unquote_yaml_scalar,
    upsert_yaml_2level_scalars,
};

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

fn split_dsh_managed_block(existing: &str) -> Option<(&str, &str)> {
    let (before, managed) = existing.split_once(DSH_MANAGED_BEGIN_MARKER)?;
    let (_, after) = managed.split_once(DSH_MANAGED_END_MARKER)?;
    Some((before, after.strip_prefix('\n').unwrap_or(after)))
}

fn merge_dsh_patch_text(existing: &str, managed: &str) -> String {
    let normalized = ensure_lf(existing);
    if let Some((before, after)) = split_dsh_managed_block(&normalized) {
        return format!("{before}{managed}{after}");
    }
    let before = normalized.trim_end();
    if before.is_empty() {
        managed.to_owned()
    } else {
        format!("{before}\n\n{managed}")
    }
}

fn credentials_layout_error(path: &Path) -> HarnessError {
    // The YAML editor's diagnostics may quote values from the credential document.
    HarnessError::UnsupportedYamlLayout {
        path: path.to_path_buf(),
        detail: "expected a version-1 credential mapping and an editable Liftgate reference"
            .to_owned(),
    }
}

fn parse_credentials(path: &Path, text: &str) -> Result<YamlDocument, HarnessError> {
    let mut doc = parse_yaml_document(text).map_err(|_| credentials_layout_error(path))?;
    let mut versions = doc
        .sections
        .iter()
        .filter(|section| section.key.as_deref() == Some("version"));
    if let Some(section) = versions.next() {
        let version = section
            .lines
            .first()
            .and_then(|line| split_yaml_key_and_rhs(strip_yaml_inline_comment(line).trim()));
        if version.is_none_or(|(_, rhs)| rhs != "1") || versions.next().is_some() {
            return Err(credentials_layout_error(path));
        }
    } else {
        // DSH's pre-release format was a flat mapping of references.
        if doc
            .sections
            .iter()
            .any(|section| matches!(section.key.as_deref(), Some("refs" | "records")))
        {
            return Err(credentials_layout_error(path));
        }
        if let Some(first_key) = doc
            .sections
            .iter()
            .position(|section| section.key.is_some())
        {
            let mut lines = vec!["refs:\n".to_owned()];
            for section in doc.sections.drain(first_key..) {
                lines.extend(section.lines.into_iter().map(|line| format!("  {line}")));
            }
            doc.sections.push(YamlTopSection {
                key: Some("refs".to_owned()),
                lines,
            });
        }
        doc.sections.insert(
            0,
            YamlTopSection {
                key: Some("version".to_owned()),
                lines: vec!["version: 1\n".to_owned()],
            },
        );
    }
    Ok(doc)
}

fn read_credential_ref(doc: &YamlDocument, path: &Path) -> Result<Option<String>, HarnessError> {
    let mut sections = doc
        .sections
        .iter()
        .filter(|section| section.key.as_deref() == Some("refs"));
    let Some(section) = sections.next() else {
        return Ok(None);
    };
    if sections.next().is_some() {
        return Err(credentials_layout_error(path));
    }
    let parsed = parse_mapping_section(&section.lines, doc.default_indent, true)
        .map_err(|_| credentials_layout_error(path))?;
    let mut entries = parsed
        .children
        .iter()
        .filter(|child| child.key.as_deref() == Some(DSH_PERSISTENT_API_KEY_REF));
    let Some(entry) = entries.next() else {
        return Ok(None);
    };
    let Some((line, rest)) = entry.lines.split_first() else {
        return Err(credentials_layout_error(path));
    };
    let value = split_yaml_key_and_rhs(strip_yaml_inline_comment(line).trim())
        .map(|(_, rhs)| rhs)
        .filter(|rhs| !rhs.is_empty() && !rhs.starts_with(['|', '>', '&', '*', '!']));
    if entries.next().is_some()
        || rest
            .iter()
            .any(|line| !strip_yaml_inline_comment(line).trim().is_empty())
    {
        return Err(credentials_layout_error(path));
    }
    value
        .map(|rhs| Some(rhs.to_owned()))
        .ok_or_else(|| credentials_layout_error(path))
}

fn update_credentials(
    path: &Path,
    text: &str,
    api_key: &str,
) -> Result<(String, DshCredentialRecord), HarnessError> {
    let mut doc = parse_credentials(path, text)?;
    let previous_value = read_credential_ref(&doc, path)?;
    let desired = YamlScalar::Str(api_key.to_owned());
    let updated = upsert_yaml_2level_scalars(
        &mut doc,
        "refs",
        &[(DSH_PERSISTENT_API_KEY_REF, desired.clone())],
    )
    .map_err(|_| credentials_layout_error(path))?;
    let rendered =
        render_and_validate_yaml_document(&doc).map_err(|_| credentials_layout_error(path))?;
    Ok((
        rendered,
        DshCredentialRecord {
            previous_value,
            wrote_value: desired.render(),
            refs_was_absent: updated.section_was_absent,
            previous_header_rhs: updated.previous_header_rhs,
        },
    ))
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
    let key_ref = if paths.credentials_path.is_some() {
        DSH_PERSISTENT_API_KEY_REF
    } else {
        DSH_EPHEMERAL_API_KEY_ENV
    };
    let managed_block = render_dsh_managed_patch_block(params, key_ref, enable_ptc_code_mode);
    if print_only {
        return Ok(managed_block);
    }

    let (patch_existed, existing_patch) = read_optional_utf8_file(&paths.config_path)?;
    let merged_patch = merge_dsh_patch_text(&existing_patch, &managed_block);
    let ledger_key = ledger_key_for_path(&paths.config_path);
    let mut ledger = match ledger_path {
        Some(path) => read_config_sync_ledger(path)?,
        None => Default::default(),
    };
    let first_sync = !ledger.dsh.contains_key(&ledger_key);
    let record = ledger.dsh.entry(ledger_key).or_default();
    if first_sync {
        record.global = global;
        record.patch_existed_before_sync = patch_existed;
    }
    let credentials_write = if let Some(path) = &paths.credentials_path {
        let (existed, existing) = read_optional_utf8_file(path)?;
        let (rendered, mut updated) = update_credentials(path, &existing, &params.api_key)?;
        if let Some(prior) = record.credential.take() {
            updated = DshCredentialRecord {
                wrote_value: updated.wrote_value,
                ..prior
            };
        } else if first_sync {
            record.credentials_existed_before_sync = existed;
        } else {
            let (_, prior) = update_credentials(
                path,
                record
                    .previous_credentials_text
                    .as_deref()
                    .unwrap_or_default(),
                &params.api_key,
            )?;
            updated = prior;
        }
        record.credential = Some(updated);
        record.previous_credentials_text = None;
        Some((path, rendered))
    } else {
        None
    };

    backup_once_if_exists(&paths.config_path)?;
    if let Some((path, _)) = &credentials_write {
        backup_once_if_exists(path)?;
    }
    if let Some(path) = ledger_path {
        write_config_sync_ledger(path, &ledger)?;
    }
    if let Some((path, rendered)) = credentials_write {
        write_file_atomic(path, rendered.as_bytes(), true)?;
    }
    write_file_atomic(&paths.config_path, merged_patch.as_bytes(), false)?;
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
    let record = ledger.dsh.remove(&ledger_key);
    let (patch_exists, current_patch) = read_optional_utf8_file(&paths.config_path)?;
    let normalized = ensure_lf(&current_patch);
    let stripped = split_dsh_managed_block(&normalized).map(|(before, after)| {
        let before = before.trim_end_matches('\n');
        let after = after.trim_start_matches('\n');
        match (before.is_empty(), after.is_empty()) {
            (true, _) => after.to_owned(),
            (false, true) => format!("{before}\n"),
            (false, false) => format!("{before}\n\n{after}"),
        }
    });

    let mut changed = false;
    if let Some(path) = &paths.credentials_path
        && let Some(record) = &record
    {
        let (exists, text) = read_optional_utf8_file(path)?;
        if exists {
            let mut doc = parse_credentials(path, &text)?;
            let legacy;
            let credential = if let Some(credential) = &record.credential {
                Some(credential)
            } else if record.global
                && let Some(wrote_value) = read_credential_ref(&doc, path)?
            {
                let (_, previous) = update_credentials(
                    path,
                    record
                        .previous_credentials_text
                        .as_deref()
                        .unwrap_or_default(),
                    "",
                )?;
                legacy = DshCredentialRecord {
                    wrote_value,
                    ..previous
                };
                Some(&legacy)
            } else {
                None
            };
            if let Some(credential) = credential
                && revert_yaml_2level_scalars(
                    &mut doc,
                    "refs",
                    credential.refs_was_absent,
                    credential.previous_header_rhs.as_deref(),
                    &BTreeMap::from([(
                        DSH_PERSISTENT_API_KEY_REF.to_owned(),
                        credential.previous_value.clone(),
                    )]),
                    &BTreeMap::from([(
                        DSH_PERSISTENT_API_KEY_REF.to_owned(),
                        credential.wrote_value.clone(),
                    )]),
                )
                .map_err(|_| credentials_layout_error(path))?
            {
                if !record.credentials_existed_before_sync
                    && doc.sections.iter().all(|section| {
                        section.key.as_deref() == Some("version")
                            && section
                                .lines
                                .iter()
                                .skip(1)
                                .all(|line| line.trim().is_empty())
                    })
                {
                    remove_file(path)?;
                } else {
                    let rendered = render_and_validate_yaml_document(&doc)
                        .map_err(|_| credentials_layout_error(path))?;
                    write_file_atomic(path, rendered.as_bytes(), true)?;
                }
                changed = true;
            }
        }
    }

    if patch_exists && let Some(stripped) = stripped {
        if stripped.trim().is_empty()
            && record
                .as_ref()
                .is_none_or(|record| !record.patch_existed_before_sync)
        {
            remove_file(&paths.config_path)?;
        } else {
            write_file_atomic(&paths.config_path, stripped.as_bytes(), false)?;
        }
        changed = true;
    }

    if let Some(path) = ledger_path
        && record.is_some()
    {
        write_config_sync_ledger(path, &ledger)?;
    }
    Ok(changed)
}

fn remove_file(path: &Path) -> Result<(), HarnessError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(HarnessError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}
