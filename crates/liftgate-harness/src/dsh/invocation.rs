//! DeepSeek Harness (`dsh`) CLI profile/patch prefix parser and invocation classifier.

use std::ffi::OsString;
use std::path::Path;

/// Default `dsh` profile booted when `lg dsh` is invoked without a profile name.
pub const DSH_DEFAULT_PROFILE: &str = "web";

/// Classification of a `dsh` CLI invocation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DshInvocationKind {
    /// Help, version, config dump, or `dsh plugin ...` invocation executed directly without
    /// starting Liftgate or injecting an ephemeral `--patch` overlay.
    DirectPassthrough,
    /// Profile launch (`web`, `headless`, `acp`, `sdk`, `sdk-minimal`, or custom profile) routed
    /// through Liftgate via an ephemeral `--patch <overlay.yml>`.
    GatewaySession(DshParsedBootArgs),
}

/// Decomposed `dsh` launcher flags (`--profile`, `--from-default-profile`, `--patch`) and
/// forwarded inner `<app-args...>` matching `apps/cli/src/args.ts` rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DshParsedBootArgs {
    pub profile: String,
    pub from_default_profile: Option<String>,
    pub user_patches: Vec<String>,
    pub app_args: Vec<String>,
}

/// Classifies `dsh` passthrough arguments according to `@deepseek-ai/dsh`'s two-stage Commander
/// grammar (`apps/cli/src/args.ts`).
#[must_use]
pub fn classify_dsh_invocation(passthrough_args: &[String]) -> DshInvocationKind {
    if passthrough_args.first().is_some_and(|a| a == "plugin") {
        return DshInvocationKind::DirectPassthrough;
    }

    let mut profile: Option<String> = None;
    let mut from_default_profile: Option<String> = None;
    let mut user_patches: Vec<String> = Vec::new();
    let mut idx = 0usize;

    // In `dsh`, a leading non-flag argument `<name>` abbreviates `--profile <name>`.
    if let Some(first) = passthrough_args.first()
        && !first.starts_with('-')
    {
        profile = Some(first.clone());
        idx = 1;
    }

    while let Some(tok) = passthrough_args.get(idx) {
        if matches!(tok.as_str(), "-V" | "--version") {
            return DshInvocationKind::DirectPassthrough;
        }
        if matches!(
            tok.as_str(),
            "--dump-config" | "--dump-default-config" | "--dump-config-schema"
        ) {
            return DshInvocationKind::DirectPassthrough;
        }
        if tok == "--profile" {
            let Some(val) = passthrough_args.get(idx + 1) else {
                return DshInvocationKind::DirectPassthrough;
            };
            profile = Some(val.clone());
            idx += 2;
            continue;
        }
        if let Some(val) = tok.strip_prefix("--profile=") {
            profile = Some(val.to_owned());
            idx += 1;
            continue;
        }
        if tok == "--from-default-profile" {
            let Some(val) = passthrough_args.get(idx + 1) else {
                return DshInvocationKind::DirectPassthrough;
            };
            from_default_profile = Some(val.clone());
            idx += 2;
            continue;
        }
        if let Some(val) = tok.strip_prefix("--from-default-profile=") {
            from_default_profile = Some(val.to_owned());
            idx += 1;
            continue;
        }
        if tok == "--patch" {
            let Some(val) = passthrough_args.get(idx + 1) else {
                return DshInvocationKind::DirectPassthrough;
            };
            user_patches.push(val.clone());
            idx += 2;
            continue;
        }
        if let Some(val) = tok.strip_prefix("--patch=") {
            user_patches.push(val.to_owned());
            idx += 1;
            continue;
        }
        // First unknown token begins the booted profile app's arguments.
        break;
    }

    let app_args: Vec<String> = passthrough_args.get(idx..).unwrap_or_default().to_vec();

    // `-h` / `--help` either standalone or inside `<profile> --help` prints help and exits.
    if app_args
        .iter()
        .any(|a| matches!(a.as_str(), "-h" | "--help"))
    {
        return DshInvocationKind::DirectPassthrough;
    }

    DshInvocationKind::GatewaySession(DshParsedBootArgs {
        profile: profile.unwrap_or_else(|| DSH_DEFAULT_PROFILE.to_owned()),
        from_default_profile,
        user_patches,
        app_args,
    })
}

/// Assembles final `dsh` argv placing `--profile <name>`, any user `--patch` flags, and Liftgate's
/// ephemeral `--patch <overlay_path>` strictly ahead of inner `<app-args...>`.
#[must_use]
pub fn build_dsh_boot_argv(
    prefix_args: &[std::path::PathBuf],
    parsed: &DshParsedBootArgs,
    ephemeral_overlay: &Path,
) -> Vec<OsString> {
    let mut out: Vec<OsString> = Vec::with_capacity(
        prefix_args.len() + 4 + parsed.user_patches.len() * 2 + parsed.app_args.len(),
    );
    out.extend(prefix_args.iter().map(OsString::from));
    out.push(OsString::from("--profile"));
    out.push(OsString::from(&parsed.profile));
    if let Some(ref tpl) = parsed.from_default_profile {
        out.push(OsString::from("--from-default-profile"));
        out.push(OsString::from(tpl));
    }
    for user_patch in &parsed.user_patches {
        out.push(OsString::from("--patch"));
        out.push(OsString::from(user_patch));
    }
    out.push(OsString::from("--patch"));
    out.push(ephemeral_overlay.as_os_str().to_os_string());
    out.extend(parsed.app_args.iter().map(OsString::from));
    out
}
