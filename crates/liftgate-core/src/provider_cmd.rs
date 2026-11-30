//! Headless engine behind `lg provider`: list, show, add, login, logout, use, enable, disable,
//! test, models, opt and remove.
//!
//! Provider profiles and keys live with the gateway. Against a local gateway the CLI edits
//! `~/.liftgate/providers.json` / `credentials.json` and hot-reloads a running daemon; against a
//! remote gateway (`lg remote`) it reads through the gateway API and only `use` / `opt` mutate.

use std::io::Read as _;
use std::sync::Arc;
use std::time::Duration;

use liftgate_server::acp_client::LiveAcpClient;
use liftgate_server::provider_runtime::{
    ProviderProbeReport, ProviderRegistryError, ProviderRuntimeRegistry, ProviderSnapshot,
};
use liftgate_types::config::{ModelId, ProxyUrl};
use liftgate_types::provider::{
    ApiKeySource, OptimizationMode, OptimizationPolicy, ProviderCapabilities, ProviderDriverKind,
    ProviderId, ProviderProfileConfig, context_limits_for_driver,
};
use liftgate_types::telemetry::{
    GatewayTelemetrySnapshot, ProviderReadiness, ProviderTelemetrySummary,
};
use serde::Serialize;

use crate::cli::{ProviderAddArgs, ProviderCommand, ProviderLoginArgs, ProviderOptArgs};
use crate::client::GatewayClient;
use crate::daemon::{is_pid_alive, resolve_client_api_key};
use crate::error::{CliError, GatewayTransportError};
use crate::state::{
    EffectiveTargetMode, StatePaths, resolve_effective_agy_bin, resolve_effective_agy_proxy,
    resolve_effective_target_mode,
};

const MAX_STDIN_SECRET_BYTES: u64 = 16 * 1024;
const DEFAULT_GATEWAY_BASE_URL: &str = "http://127.0.0.1:8787";

/// Where a report's provider data came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RegistrySource {
    /// The running local gateway.
    Gateway,
    /// A remote gateway selected with `lg remote`.
    RemoteGateway,
    /// `~/.liftgate/providers.json` (no gateway running).
    LocalFile,
}

/// How a change reached the gateway.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GatewaySync {
    /// Saved locally and hot-reloaded into the running gateway.
    Reloaded,
    /// Saved locally; the running gateway could not reload it (restart it to apply).
    ReloadFailed,
    /// Saved locally; applies when the gateway next starts.
    Offline,
    /// Applied on the remote gateway.
    Remote,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProviderListReport {
    pub source: RegistrySource,
    #[serde(flatten)]
    pub snapshot: ProviderSnapshot,
}

/// Ready-to-paste ways to route traffic to one provider.
#[derive(Clone, Debug, Serialize)]
pub struct ProviderUsageHints {
    pub launch: String,
    pub openai_base_url: String,
    pub anthropic_base_url: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProviderDetailReport {
    pub source: RegistrySource,
    pub provider: ProviderTelemetrySummary,
    pub capabilities: ProviderCapabilities,
    pub optimization_mode: OptimizationMode,
    pub optimization: OptimizationPolicy,
    /// `true` when the provider follows the global policy instead of its own override.
    pub optimization_inherited: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    pub models: Vec<ProviderModelRow>,
    pub usage: ProviderUsageHints,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProviderMutationReport {
    pub headline: String,
    pub provider_id: String,
    pub active_provider: String,
    pub sync: GatewaySync,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProviderTestRow {
    pub provider_id: String,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<ProviderProbeReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProviderTestReport {
    pub results: Vec<ProviderTestRow>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProviderLoginReport {
    pub provider_id: String,
    pub auth_source: String,
    pub sync: GatewaySync,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test: Option<ProviderTestRow>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProviderModelsReport {
    pub provider_id: String,
    pub driver: ProviderDriverKind,
    pub default_model: String,
    pub fast_model: Option<String>,
    pub title_model: Option<String>,
    pub models: Vec<ProviderModelRow>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProviderModelRow {
    pub id: String,
    pub display_name: String,
    pub context_window_tokens: u64,
    pub auto_compact_token_limit: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProviderOptReport {
    pub updated: bool,
    pub mode: OptimizationMode,
    pub policy: OptimizationPolicy,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync: Option<GatewaySync>,
}

#[derive(Clone, Debug)]
pub enum ProviderCommandOutcome {
    List(ProviderListReport),
    Show(Box<ProviderDetailReport>),
    Mutated(ProviderMutationReport),
    Login(ProviderLoginReport),
    Test(ProviderTestReport),
    Models(ProviderModelsReport),
    Opt(ProviderOptReport),
}

/// How `login` / `add --api-key-stdin` obtain the secret: the binary prompts with hidden input
/// on a terminal and passes it in; otherwise it is read from (piped) standard input.
#[derive(Debug)]
pub enum SecretInput {
    Provided(String),
    Stdin,
}

/// The gateway the CLI talks to, if any.
enum GatewayLink {
    Local(GatewayClient),
    Remote(GatewayClient),
    Offline,
}

impl GatewayLink {
    fn client(&self) -> Option<&GatewayClient> {
        match self {
            Self::Local(c) | Self::Remote(c) => Some(c),
            Self::Offline => None,
        }
    }

    const fn source(&self) -> RegistrySource {
        match self {
            Self::Local(_) => RegistrySource::Gateway,
            Self::Remote(_) => RegistrySource::RemoteGateway,
            Self::Offline => RegistrySource::LocalFile,
        }
    }

    fn base_url(&self) -> String {
        self.client().map_or_else(
            || DEFAULT_GATEWAY_BASE_URL.to_owned(),
            |c| c.base_url().to_owned(),
        )
    }

    /// Refuses local-file mutations while a remote gateway is selected.
    fn require_local(&self) -> Result<(), CliError> {
        match self {
            Self::Remote(c) => Err(CliError::RemoteProviderConfig {
                url: c.base_url().to_owned(),
            }),
            Self::Local(_) | Self::Offline => Ok(()),
        }
    }

    /// Hot-reloads `providers.json` / `credentials.json` into a running local gateway.
    async fn sync_local_change(&self) -> GatewaySync {
        match self {
            Self::Local(c) => {
                if c.reload_providers().await.is_ok() {
                    GatewaySync::Reloaded
                } else {
                    GatewaySync::ReloadFailed
                }
            }
            Self::Remote(_) => GatewaySync::Remote,
            Self::Offline => GatewaySync::Offline,
        }
    }
}

pub async fn execute_provider_command(
    state_paths: &StatePaths,
    action: Option<ProviderCommand>,
    secret: SecretInput,
) -> Result<ProviderCommandOutcome, CliError> {
    let link = gateway_link(state_paths).await?;
    match action {
        None | Some(ProviderCommand::List) => Ok(ProviderCommandOutcome::List(
            inspect_providers(state_paths, &link).await?,
        )),
        Some(ProviderCommand::Show(arg)) => Ok(ProviderCommandOutcome::Show(Box::new(
            show_provider(state_paths, &link, &arg.id).await?,
        ))),
        Some(ProviderCommand::Add(args)) => Ok(ProviderCommandOutcome::Mutated(
            add_provider(state_paths, &link, *args, secret).await?,
        )),
        Some(ProviderCommand::Login(args)) => Ok(ProviderCommandOutcome::Login(
            login_provider(state_paths, &link, args, secret).await?,
        )),
        Some(ProviderCommand::Logout(arg)) => Ok(ProviderCommandOutcome::Mutated(
            logout_provider(state_paths, &link, &arg.id).await?,
        )),
        Some(ProviderCommand::Use(arg)) => Ok(ProviderCommandOutcome::Mutated(
            use_provider(state_paths, &link, &arg.id).await?,
        )),
        Some(ProviderCommand::Enable(arg)) => Ok(ProviderCommandOutcome::Mutated(
            set_enabled(state_paths, &link, &arg.id, true).await?,
        )),
        Some(ProviderCommand::Disable(arg)) => Ok(ProviderCommandOutcome::Mutated(
            set_enabled(state_paths, &link, &arg.id, false).await?,
        )),
        Some(ProviderCommand::Test(args)) => Ok(ProviderCommandOutcome::Test(
            test_providers(state_paths, &link, args.id.as_deref(), args.all).await?,
        )),
        Some(ProviderCommand::Models(arg)) => Ok(ProviderCommandOutcome::Models(
            list_models(state_paths, &link, arg.id.as_deref()).await?,
        )),
        Some(ProviderCommand::Opt(args)) => Ok(ProviderCommandOutcome::Opt(
            set_optimization(state_paths, &link, args).await?,
        )),
        Some(ProviderCommand::Remove(arg)) => Ok(ProviderCommandOutcome::Mutated(
            remove_provider(state_paths, &link, &arg.id).await?,
        )),
    }
}

async fn gateway_link(state_paths: &StatePaths) -> Result<GatewayLink, CliError> {
    let settings = state_paths.read_settings()?;
    match resolve_effective_target_mode(None, None, None, &settings)? {
        EffectiveTargetMode::Remote { endpoint, api_key } => {
            let client = GatewayClient::from_endpoint(endpoint, api_key);
            if client.check_health(Duration::from_secs(3)).await {
                Ok(GatewayLink::Remote(client))
            } else {
                Err(CliError::GatewayUnreachable {
                    url: format!("{}/healthz", client.base_url()),
                    source: GatewayTransportError::NotRunning,
                })
            }
        }
        EffectiveTargetMode::Local { explicit_listen } => {
            let daemon = state_paths.read_daemon().ok().flatten();
            let candidate = match (explicit_listen, daemon) {
                (Some(addr), daemon) => {
                    let key = resolve_client_api_key(None, daemon.as_ref(), addr);
                    Some(GatewayClient::new(addr, key))
                }
                (None, Some(d)) if is_pid_alive(d.pid) => {
                    let key = resolve_client_api_key(None, Some(&d), d.listen);
                    Some(GatewayClient::new(d.listen, key))
                }
                (None, _) => None,
            };
            match candidate {
                Some(client) if client.check_health(Duration::from_millis(800)).await => {
                    Ok(GatewayLink::Local(client))
                }
                _ => Ok(GatewayLink::Offline),
            }
        }
    }
}

fn load_local_registry(state_paths: &StatePaths) -> Result<ProviderRuntimeRegistry, CliError> {
    let settings = state_paths.read_settings()?;
    let default_proxy = resolve_effective_agy_proxy(None, &settings)?;
    ProviderRuntimeRegistry::load_from_dir(
        state_paths.root(),
        &ModelId::fallback_primary(),
        default_proxy,
    )
    .map_err(registry_error)
}

const fn registry_error(source: ProviderRegistryError) -> CliError {
    CliError::ProviderRegistry { source }
}

fn parse_provider_id(raw: &str) -> Result<ProviderId, CliError> {
    ProviderId::try_new(raw).map_err(|source| CliError::InvalidProviderId {
        raw: raw.to_owned(),
        source,
    })
}

fn unknown_provider(id: &ProviderId) -> CliError {
    registry_error(ProviderRegistryError::UnknownProvider {
        provider_id: id.as_str().to_owned(),
    })
}

fn snapshot_from_telemetry(snap: GatewayTelemetrySnapshot) -> ProviderSnapshot {
    ProviderSnapshot {
        active_provider: snap.active_provider,
        optimization_mode: snap.optimization_mode,
        optimization_policy: snap.optimization_policy,
        providers: snap.providers,
    }
}

async fn current_snapshot(
    state_paths: &StatePaths,
    link: &GatewayLink,
) -> Result<ProviderSnapshot, CliError> {
    if let Some(client) = link.client() {
        let snap = client.fetch_telemetry().await?;
        if !snap.providers.is_empty() {
            return Ok(snapshot_from_telemetry(snap));
        }
    }
    Ok(load_local_registry(state_paths)?.snapshot())
}

async fn inspect_providers(
    state_paths: &StatePaths,
    link: &GatewayLink,
) -> Result<ProviderListReport, CliError> {
    Ok(ProviderListReport {
        source: link.source(),
        snapshot: current_snapshot(state_paths, link).await?,
    })
}

fn usage_hints(base_url: &str, id: &ProviderId) -> ProviderUsageHints {
    ProviderUsageHints {
        launch: format!("lg cx -P {id}"),
        openai_base_url: format!("{base_url}/p/{id}/v1"),
        anthropic_base_url: format!("{base_url}/p/{id}"),
    }
}

async fn show_provider(
    state_paths: &StatePaths,
    link: &GatewayLink,
    raw_id: &str,
) -> Result<ProviderDetailReport, CliError> {
    let id = parse_provider_id(raw_id)?;
    let usage = usage_hints(&link.base_url(), &id);
    if let GatewayLink::Remote(client) = link {
        let snap = snapshot_from_telemetry(client.fetch_telemetry().await?);
        let provider = snap
            .providers
            .into_iter()
            .find(|p| p.id == id.as_str())
            .ok_or_else(|| unknown_provider(&id))?;
        let models = client
            .fetch_models_for_route(Some(id.as_str()))
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|m| {
                let (ctx, compact) = if m.context_window > 0 {
                    (m.context_window, m.auto_compact_token_limit)
                } else {
                    context_limits_for_driver(&m.id, provider.driver)
                };
                ProviderModelRow {
                    id: m.id,
                    display_name: m.display_name,
                    context_window_tokens: ctx,
                    auto_compact_token_limit: compact,
                }
            })
            .collect();
        return Ok(ProviderDetailReport {
            source: RegistrySource::RemoteGateway,
            capabilities: ProviderCapabilities::for_driver(provider.driver),
            provider,
            optimization_mode: snap.optimization_mode,
            optimization: snap.optimization_policy,
            optimization_inherited: true,
            command: None,
            models,
            usage,
        });
    }
    let reg = load_local_registry(state_paths)?;
    let cfg = reg.config_snapshot();
    let profile = cfg.get(&id).cloned().ok_or_else(|| unknown_provider(&id))?;
    let provider = reg
        .snapshot()
        .providers
        .into_iter()
        .find(|p| p.id == id.as_str())
        .ok_or_else(|| unknown_provider(&id))?;
    let optimization = profile
        .optimization
        .clone()
        .unwrap_or_else(|| cfg.optimization.clone());
    Ok(ProviderDetailReport {
        source: link.source(),
        capabilities: profile.capabilities(),
        provider,
        optimization_mode: optimization.mode(),
        optimization,
        optimization_inherited: profile.optimization.is_none(),
        command: profile
            .command
            .as_ref()
            .map(|p| p.display().to_string())
            .or_else(|| profile.driver.default_binary_name().map(str::to_owned)),
        models: profile
            .effective_models()
            .into_iter()
            .map(|m| ProviderModelRow {
                id: m.id,
                display_name: m.display_name,
                context_window_tokens: m.context_window_tokens,
                auto_compact_token_limit: m.auto_compact_token_limit,
            })
            .collect(),
        usage,
    })
}

fn driver_for(id: &ProviderId, explicit: Option<&str>) -> Result<ProviderDriverKind, CliError> {
    if let Some(raw) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return ProviderDriverKind::from_slug(raw).ok_or_else(|| CliError::UnknownProviderDriver {
            raw: raw.to_owned(),
        });
    }
    match id.as_str() {
        ProviderId::AGY => Ok(ProviderDriverKind::AgyAcp),
        ProviderId::OPENAI => Ok(ProviderDriverKind::OpenAiResponses),
        ProviderId::ANTHROPIC => Ok(ProviderDriverKind::AnthropicMessages),
        ProviderId::GEMINI => Ok(ProviderDriverKind::GoogleGemini),
        ProviderId::CODEX_APP_SERVER => Ok(ProviderDriverKind::CodexAppServer),
        ProviderId::GROK_ACP => Ok(ProviderDriverKind::GrokAcp),
        other => Err(CliError::CustomProviderNeedsDriver {
            id: other.to_owned(),
        }),
    }
}

fn read_secret(input: SecretInput) -> Result<String, CliError> {
    let raw = match input {
        SecretInput::Provided(secret) => secret,
        SecretInput::Stdin => {
            let mut buf = String::new();
            std::io::stdin()
                .take(MAX_STDIN_SECRET_BYTES)
                .read_to_string(&mut buf)
                .map_err(|source| CliError::ReadApiKey { source })?;
            buf
        }
    };
    let secret = raw.trim().to_owned();
    if secret.is_empty() {
        return Err(CliError::EmptyApiKey);
    }
    Ok(secret)
}

fn readiness_hint(id: &ProviderId, readiness: Option<ProviderReadiness>) -> Option<String> {
    match readiness? {
        ProviderReadiness::MissingCredentials => Some(format!(
            "`{id}` has no API key yet: run `lg provider login {id}`."
        )),
        ProviderReadiness::Disabled => Some(format!(
            "`{id}` is disabled: run `lg provider enable {id}`."
        )),
        ProviderReadiness::Ready | ProviderReadiness::Unknown => None,
    }
}

fn apply_proxy_flag(profile: &mut ProviderProfileConfig, raw: &str) -> Result<(), CliError> {
    match raw.to_ascii_lowercase().as_str() {
        "off" | "none" | "direct" => {
            profile.proxy = None;
            profile.force_direct_proxy = true;
        }
        "inherit" => {
            profile.proxy = None;
            profile.force_direct_proxy = false;
        }
        _ => {
            profile.proxy = Some(ProxyUrl::try_new(raw)?);
            profile.force_direct_proxy = false;
        }
    }
    Ok(())
}

fn optional_model(raw: &str) -> Result<Option<ModelId>, CliError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(ModelId::try_new(trimmed)?))
    }
}

async fn add_provider(
    state_paths: &StatePaths,
    link: &GatewayLink,
    args: ProviderAddArgs,
    secret: SecretInput,
) -> Result<ProviderMutationReport, CliError> {
    link.require_local()?;
    let id = parse_provider_id(&args.id)?;
    let reg = load_local_registry(state_paths)?;
    let existing = reg.config_snapshot().get(&id).cloned();
    let is_new = existing.is_none();
    let mut profile = match existing {
        Some(mut profile) => {
            if args.driver.is_some() {
                profile.driver = driver_for(&id, args.driver.as_deref())?;
            }
            profile
        }
        None => {
            ProviderProfileConfig::builtin(id.clone(), driver_for(&id, args.driver.as_deref())?)
        }
    };

    if let Some(name) = args
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        name.clone_into(&mut profile.display_name);
    }
    if let Some(ep) = args.endpoint.as_deref().map(str::trim) {
        profile.endpoint = (!ep.is_empty()).then(|| ep.to_owned());
    }
    if let Some(model) = args
        .default_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        profile.default_model = ModelId::try_new(model)?;
    }
    if let Some(raw) = args.fast_model.as_deref() {
        profile.fast_model = optional_model(raw)?;
    }
    if let Some(raw) = args.title_model.as_deref() {
        profile.title_model = optional_model(raw)?;
    }
    if let Some(bin) = args.bin {
        profile.command = Some(bin);
    }
    if let Some(raw) = args
        .proxy
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        apply_proxy_flag(&mut profile, raw)?;
    }
    if let Some(raw) = args.opt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        profile.optimization = if matches!(raw.to_ascii_lowercase().as_str(), "inherit" | "clear") {
            None
        } else {
            Some(OptimizationPolicy::from_slug(raw).ok_or_else(|| {
                CliError::InvalidOptimizationMode {
                    raw: raw.to_owned(),
                }
            })?)
        };
    }

    let secret_to_store = if args.api_key_stdin {
        profile.auth = ApiKeySource::Stored;
        Some(read_secret(secret)?)
    } else if let Some(var) = args
        .api_key_env
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        profile.auth = ApiKeySource::Env {
            var: var.to_owned(),
        };
        None
    } else if args.clear_auth {
        profile.auth = ApiKeySource::None;
        Some(String::new())
    } else {
        None
    };

    reg.upsert_provider(profile, secret_to_store)
        .map_err(registry_error)?;
    if args.make_active {
        reg.set_active_provider(&id).map_err(registry_error)?;
    }
    let sync = link.sync_local_change().await;
    Ok(ProviderMutationReport {
        headline: if is_new {
            format!("Added provider `{id}`")
        } else {
            format!("Updated provider `{id}`")
        },
        provider_id: id.as_str().to_owned(),
        active_provider: reg.active_provider().as_str().to_owned(),
        sync,
        hint: readiness_hint(&id, reg.readiness(&id)),
    })
}

async fn login_provider(
    state_paths: &StatePaths,
    link: &GatewayLink,
    args: ProviderLoginArgs,
    secret: SecretInput,
) -> Result<ProviderLoginReport, CliError> {
    link.require_local()?;
    let id = parse_provider_id(&args.id)?;
    let reg = load_local_registry(state_paths)?;
    let mut profile = reg
        .config_snapshot()
        .get(&id)
        .cloned()
        .ok_or_else(|| unknown_provider(&id))?;
    if profile.driver == ProviderDriverKind::AgyAcp {
        return Err(CliError::ProviderUsesCliLogin {
            id: id.as_str().to_owned(),
            command: "lg agy login",
        });
    }
    let secret_to_store = match args.env.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(var) => {
            profile.auth = ApiKeySource::Env {
                var: var.to_owned(),
            };
            None
        }
        None => {
            profile.auth = ApiKeySource::Stored;
            Some(read_secret(secret)?)
        }
    };
    let auth_source = profile.auth.summary_label();
    reg.upsert_provider(profile, secret_to_store)
        .map_err(registry_error)?;
    let sync = link.sync_local_change().await;
    let test = if args.no_test {
        None
    } else {
        Some(probe_one(link, Some(&reg), state_paths, &id).await)
    };
    Ok(ProviderLoginReport {
        provider_id: id.as_str().to_owned(),
        auth_source,
        sync,
        test,
    })
}

async fn logout_provider(
    state_paths: &StatePaths,
    link: &GatewayLink,
    raw_id: &str,
) -> Result<ProviderMutationReport, CliError> {
    link.require_local()?;
    let id = parse_provider_id(raw_id)?;
    let reg = load_local_registry(state_paths)?;
    let mut profile = reg
        .config_snapshot()
        .get(&id)
        .cloned()
        .ok_or_else(|| unknown_provider(&id))?;
    if matches!(profile.auth, ApiKeySource::Stored) {
        profile.auth = ProviderProfileConfig::builtin(id.clone(), profile.driver).auth;
    }
    reg.upsert_provider(profile, Some(String::new()))
        .map_err(registry_error)?;
    let sync = link.sync_local_change().await;
    Ok(ProviderMutationReport {
        headline: format!("Forgot the stored API key of `{id}`"),
        provider_id: id.as_str().to_owned(),
        active_provider: reg.active_provider().as_str().to_owned(),
        sync,
        hint: readiness_hint(&id, reg.readiness(&id)),
    })
}

async fn use_provider(
    state_paths: &StatePaths,
    link: &GatewayLink,
    raw_id: &str,
) -> Result<ProviderMutationReport, CliError> {
    let id = parse_provider_id(raw_id)?;
    let headline = format!("New sessions now use `{id}`; running sessions keep their provider");
    if let GatewayLink::Remote(client) = link {
        client.set_active_provider(id.as_str()).await?;
        let snap = snapshot_from_telemetry(client.fetch_telemetry().await?);
        let readiness = snap
            .providers
            .iter()
            .find(|p| p.id == id.as_str())
            .map(|p| p.status);
        return Ok(ProviderMutationReport {
            headline,
            provider_id: id.as_str().to_owned(),
            active_provider: snap.active_provider,
            sync: GatewaySync::Remote,
            hint: readiness_hint(&id, readiness),
        });
    }
    let reg = load_local_registry(state_paths)?;
    reg.set_active_provider(&id).map_err(registry_error)?;
    let sync = link.sync_local_change().await;
    Ok(ProviderMutationReport {
        headline,
        provider_id: id.as_str().to_owned(),
        active_provider: id.as_str().to_owned(),
        sync,
        hint: readiness_hint(&id, reg.readiness(&id)),
    })
}

async fn set_enabled(
    state_paths: &StatePaths,
    link: &GatewayLink,
    raw_id: &str,
    enabled: bool,
) -> Result<ProviderMutationReport, CliError> {
    link.require_local()?;
    let id = parse_provider_id(raw_id)?;
    let reg = load_local_registry(state_paths)?;
    reg.set_provider_enabled(&id, enabled)
        .map_err(registry_error)?;
    let sync = link.sync_local_change().await;
    Ok(ProviderMutationReport {
        headline: if enabled {
            format!("Enabled provider `{id}`")
        } else {
            format!("Disabled provider `{id}`; requests routed to it are rejected")
        },
        provider_id: id.as_str().to_owned(),
        active_provider: reg.active_provider().as_str().to_owned(),
        sync,
        hint: if enabled {
            readiness_hint(&id, reg.readiness(&id))
        } else {
            None
        },
    })
}

async fn remove_provider(
    state_paths: &StatePaths,
    link: &GatewayLink,
    raw_id: &str,
) -> Result<ProviderMutationReport, CliError> {
    link.require_local()?;
    let id = parse_provider_id(raw_id)?;
    let reg = load_local_registry(state_paths)?;
    let is_builtin = ProviderId::is_builtin_id_or_alias(id.as_str());
    if !reg.remove_provider(&id).map_err(registry_error)? {
        return Err(unknown_provider(&id));
    }
    let sync = link.sync_local_change().await;
    Ok(ProviderMutationReport {
        headline: if is_builtin {
            format!("Reset built-in provider `{id}` to defaults and forgot its stored key")
        } else {
            format!("Removed provider `{id}`")
        },
        provider_id: id.as_str().to_owned(),
        active_provider: reg.active_provider().as_str().to_owned(),
        sync,
        hint: None,
    })
}

fn probe_failure_row(id: &ProviderId, kind: &str, error: String) -> ProviderTestRow {
    ProviderTestRow {
        provider_id: id.as_str().to_owned(),
        ok: false,
        report: None,
        error_kind: Some(kind.to_owned()),
        error: Some(error),
    }
}

/// Probes one provider through the gateway when one is running, otherwise in-process.
async fn probe_one(
    link: &GatewayLink,
    local: Option<&ProviderRuntimeRegistry>,
    state_paths: &StatePaths,
    id: &ProviderId,
) -> ProviderTestRow {
    if let Some(client) = link.client() {
        return match client.probe_provider(id.as_str()).await {
            Ok(Ok(report)) => ProviderTestRow {
                provider_id: id.as_str().to_owned(),
                ok: true,
                report: Some(report),
                error_kind: None,
                error: None,
            },
            Ok(Err(failure)) => probe_failure_row(id, &failure.kind, failure.error),
            Err(err) => probe_failure_row(
                id,
                "gateway_error",
                liftgate_types::error::format_error_chain(&err),
            ),
        };
    }
    let Some(reg) = local else {
        return probe_failure_row(
            id,
            "provider_state_error",
            "registry unavailable".to_owned(),
        );
    };
    let is_agy = reg
        .config_snapshot()
        .get(id)
        .is_some_and(|p| p.driver == ProviderDriverKind::AgyAcp);
    if is_agy {
        // Without a running gateway there is no `agy acp` process to ask; check discovery only.
        let settings = state_paths.read_settings().unwrap_or_default();
        return match resolve_effective_agy_bin(None, &settings) {
            Some(bin) => ProviderTestRow {
                provider_id: id.as_str().to_owned(),
                ok: true,
                report: Some(ProviderProbeReport {
                    ok: true,
                    provider_id: id.as_str().to_owned(),
                    driver: ProviderDriverKind::AgyAcp,
                    latency_ms: 0,
                    endpoint: None,
                    binary: Some(bin.display().to_string()),
                    models_discovered: None,
                }),
                error_kind: None,
                error: None,
            },
            None => probe_failure_row(
                id,
                "binary_not_found",
                "`agy` was not found; run `lg agy install`".to_owned(),
            ),
        };
    }
    let no_agy: Option<Arc<LiveAcpClient>> = None;
    match reg.probe_provider(id, &no_agy).await {
        Ok(report) => ProviderTestRow {
            provider_id: id.as_str().to_owned(),
            ok: true,
            report: Some(report),
            error_kind: None,
            error: None,
        },
        Err(err) => probe_failure_row(
            id,
            err.kind(),
            liftgate_types::error::format_error_chain(&err),
        ),
    }
}

async fn test_providers(
    state_paths: &StatePaths,
    link: &GatewayLink,
    raw_id: Option<&str>,
    all: bool,
) -> Result<ProviderTestReport, CliError> {
    let local = match link {
        GatewayLink::Remote(_) => None,
        GatewayLink::Local(_) | GatewayLink::Offline => Some(load_local_registry(state_paths)?),
    };
    let snapshot = current_snapshot(state_paths, link).await?;
    let targets: Vec<ProviderId> = if all {
        snapshot
            .providers
            .iter()
            .filter(|p| p.enabled)
            .filter_map(|p| ProviderId::try_new(&p.id).ok())
            .collect()
    } else {
        let raw = raw_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&snapshot.active_provider);
        vec![parse_provider_id(raw)?]
    };
    let mut results = Vec::with_capacity(targets.len());
    for id in &targets {
        let summary = snapshot.providers.iter().find(|p| p.id == id.as_str());
        if let Some(p) = summary
            && p.status == ProviderReadiness::MissingCredentials
        {
            results.push(probe_failure_row(
                id,
                "missing_credentials",
                format!(
                    "no API key ({}); run `lg provider login {id}`",
                    p.auth_source
                ),
            ));
            continue;
        }
        results.push(probe_one(link, local.as_ref(), state_paths, id).await);
    }
    Ok(ProviderTestReport { results })
}

async fn list_models(
    state_paths: &StatePaths,
    link: &GatewayLink,
    raw_id: Option<&str>,
) -> Result<ProviderModelsReport, CliError> {
    let snapshot = current_snapshot(state_paths, link).await?;
    let id = parse_provider_id(
        raw_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&snapshot.active_provider),
    )?;
    let summary = snapshot
        .providers
        .iter()
        .find(|p| p.id == id.as_str())
        .cloned()
        .ok_or_else(|| unknown_provider(&id))?;

    let mut rows: Vec<ProviderModelRow> = Vec::new();
    if let Some(client) = link.client()
        && let Ok(live) = client.fetch_models_for_route(Some(id.as_str())).await
    {
        rows = live
            .into_iter()
            .map(|m| {
                let (ctx, compact) = if m.context_window > 0 {
                    (m.context_window, m.auto_compact_token_limit)
                } else {
                    context_limits_for_driver(&m.id, summary.driver)
                };
                ProviderModelRow {
                    id: m.id,
                    display_name: m.display_name,
                    context_window_tokens: ctx,
                    auto_compact_token_limit: compact,
                }
            })
            .collect();
    }
    if rows.is_empty()
        && !matches!(link, GatewayLink::Remote(_))
        && let Some(profile) = load_local_registry(state_paths)?
            .config_snapshot()
            .get(&id)
            .cloned()
    {
        rows = profile
            .effective_models()
            .into_iter()
            .map(|m| ProviderModelRow {
                id: m.id,
                display_name: m.display_name,
                context_window_tokens: m.context_window_tokens,
                auto_compact_token_limit: m.auto_compact_token_limit,
            })
            .collect();
    }
    Ok(ProviderModelsReport {
        provider_id: id.as_str().to_owned(),
        driver: summary.driver,
        default_model: summary.default_model,
        fast_model: summary.fast_model,
        title_model: summary.title_model,
        models: rows,
    })
}

async fn set_optimization(
    state_paths: &StatePaths,
    link: &GatewayLink,
    args: ProviderOptArgs,
) -> Result<ProviderOptReport, CliError> {
    let current = current_snapshot(state_paths, link)
        .await?
        .optimization_policy;
    let has_granular = args.prompt_distillation.is_some()
        || args.tool_virtualization.is_some()
        || args.code_mode.is_some()
        || args.strip_billing.is_some()
        || args.spill.is_some()
        || args.media_retention.is_some();
    if args.mode.is_none() && !has_granular {
        return Ok(ProviderOptReport {
            updated: false,
            mode: current.mode(),
            policy: current,
            sync: None,
        });
    }

    let mut policy = match args.mode.as_deref().map(str::trim) {
        Some(raw) => {
            OptimizationPolicy::from_slug(raw).ok_or_else(|| CliError::InvalidOptimizationMode {
                raw: raw.to_owned(),
            })?
        }
        None => current,
    };
    if let Some(v) = args.prompt_distillation {
        policy.prompt_distillation = v;
    }
    if let Some(v) = args.tool_virtualization {
        policy.tool_virtualization = v;
    }
    if let Some(v) = args.code_mode {
        policy.code_mode_enhancements = v;
    }
    if let Some(v) = args.strip_billing {
        policy.strip_billing_noise = v;
    }
    if let Some(v) = args.spill {
        policy.spill_truncation = Some(v);
    }
    if let Some(v) = args.media_retention {
        policy.media_retention = v;
    }

    let sync = if let GatewayLink::Remote(client) = link {
        client
            .set_optimization_policy(&serde_json::json!({ "policy": policy }))
            .await?;
        GatewaySync::Remote
    } else {
        load_local_registry(state_paths)?
            .set_optimization_policy(policy.clone())
            .map_err(registry_error)?;
        link.sync_local_change().await
    };
    Ok(ProviderOptReport {
        updated: true,
        mode: policy.mode(),
        policy,
        sync: Some(sync),
    })
}
