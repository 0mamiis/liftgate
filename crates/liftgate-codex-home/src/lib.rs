//! The Codex home `lg cx` runs Codex in.
//!
//! A saved Codex thread keeps the provider it started with (`openai` or `agy`), and a
//! `-c model_provider=...` override would replace it when the thread is resumed. `lg cx` therefore
//! points both providers at the gateway through a home of its own, `<state root>/codex-cli/<id>`,
//! one per Codex home and gateway endpoint:
//!
//! - `config.toml` is the user's own configuration without the keys that pick an endpoint or a
//!   login ([`is_gateway_owned_key`]), with the gateway's provider, endpoint and API-key login.
//!   Project trust and dismissed notices Codex records in it are kept on the next launch.
//! - `auth.json` holds the gateway key ([`write_gateway_auth`]), never the user's own sign-in.
//! - History and harness assets (`sessions`, `skills`, `history.jsonl`, ...) are links into the
//!   user's own Codex home, so threads stay where they always were. On Windows, directories are
//!   junctions, which need no privilege; files are shared only where symbolic links are allowed.

#![forbid(unsafe_code)]

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use liftgate_state_file::{
    StateFileError, create_private_dir_all, remove_if_exists, write_json_private, write_private,
};
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use thiserror::Error;
use toml::{Table, Value};

/// Set in the Codex child of `lg cx` to the user's own Codex home, which `CODEX_HOME` no longer
/// names there.
pub const SOURCE_HOME_ENV: &str = "LIFTGATE_CODEX_SOURCE_HOME";

/// The environment variable the gateway key reaches Codex through.
pub const GATEWAY_KEY_ENV: &str = "AGY_GATEWAY_API_KEY";

/// Where gateway homes live, under Liftgate's state root.
const HOMES_DIR: &str = "codex-cli";
const CONFIG_FILE: &str = "config.toml";
const MAX_CONFIG_BYTES: usize = 4 * 1024 * 1024;

/// Root keys that choose the endpoint or the login. `model_providers` is decided per field.
const ENDPOINT_AND_LOGIN_KEYS: [&str; 6] = [
    "model_provider",
    "openai_base_url",
    "chatgpt_base_url",
    "forced_chatgpt_workspace_id",
    "forced_login_method",
    "cli_auth_credentials_store",
];

/// Provider fields that choose where requests go or which credential they carry.
const PROVIDER_ENDPOINT_AND_LOGIN_FIELDS: [&str; 9] = [
    "base_url",
    "env_key",
    "experimental_bearer_token",
    "requires_openai_auth",
    "wire_api",
    "query_params",
    "http_headers",
    "env_http_headers",
    "auth",
];

/// Tables Codex writes into its own `config.toml` while it runs: project trust and the notices
/// the user dismissed.
const CODEX_RECORDED_TABLES: [&str; 2] = ["projects", "notice"];

/// What is shared with the user's own Codex home, and how.
const SHARED: [(&str, Shared); 11] = [
    ("sessions", Shared::HistoryDir),
    ("archived_sessions", Shared::HistoryDir),
    ("skills", Shared::Dir),
    ("agents", Shared::Dir),
    ("rules", Shared::Dir),
    ("plugins", Shared::Dir),
    ("memories", Shared::Dir),
    ("AGENTS.md", Shared::File),
    ("instructions.md", Shared::File),
    ("session_index.jsonl", Shared::Log),
    ("history.jsonl", Shared::Log),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shared {
    /// Created in the user's home when missing, so the first rollout lands in their history.
    HistoryDir,
    /// Linked once the user's home has it.
    Dir,
    /// Linked once the user's home has it.
    File,
    /// Always linked: Codex creates the file where the link points when it first appends.
    Log,
}

impl Shared {
    const fn is_dir(self) -> bool {
        match self {
            Self::HistoryDir | Self::Dir => true,
            Self::File | Self::Log => false,
        }
    }
}

/// Why a gateway home could not be prepared.
#[derive(Debug, Error)]
pub enum CodexHomeError {
    #[error("failed to access `{}`", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("`{}` is larger than {limit} bytes", path.display())]
    ConfigTooLarge { path: PathBuf, limit: usize },
    /// The parse error is left out: it quotes the file, which may hold credentials.
    #[error("`{}` is not a valid Codex configuration", path.display())]
    InvalidConfig { path: PathBuf },
    #[error("failed to write the Codex configuration `{}`", path.display())]
    RenderConfig {
        path: PathBuf,
        #[source]
        source: toml::ser::Error,
    },
    #[error("expected `{}` to be a directory of Liftgate's own, not a link", path.display())]
    RedirectedHome { path: PathBuf },
    #[error(transparent)]
    State(#[from] StateFileError),
}

fn io_error(path: &Path, source: io::Error) -> CodexHomeError {
    CodexHomeError::Io {
        path: path.to_owned(),
        source,
    }
}

/// The user's own Codex home when the environment names it: the home `lg cx` was started from
/// ([`SOURCE_HOME_ENV`], set in its Codex child), else `CODEX_HOME`. `None` means Codex's
/// default, `.codex` in the user's home directory.
#[must_use]
pub fn native_home_override() -> Option<PathBuf> {
    [SOURCE_HOME_ENV, "CODEX_HOME"]
        .into_iter()
        .find_map(|name| std::env::var_os(name).filter(|value| !value.is_empty()))
        .map(PathBuf::from)
}

/// Where Codex keeps its state database: `CODEX_SQLITE_HOME` when the user set one, else their
/// own Codex home, so threads started through a gateway home are listed with their own.
#[must_use]
pub fn sqlite_home(native_home: &Path) -> PathBuf {
    std::env::var_os("CODEX_SQLITE_HOME")
        .filter(|value| !value.is_empty())
        .map_or_else(|| native_home.to_owned(), PathBuf::from)
}

/// Whether any of `paths` is a link, which a directory of Liftgate's own never is.
#[must_use]
pub fn is_redirected(paths: &[&Path]) -> bool {
    paths
        .iter()
        .any(|path| fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink()))
}

/// Whether a configuration key, split into its TOML segments, picks the endpoint or the login.
/// A gateway home sets those itself, so the user's own values are left out of it and `lg cx`
/// rejects them as `-c` overrides. Provider tuning such as `model_providers.agy.stream_max_retries`
/// is not one of them.
#[must_use]
pub fn is_gateway_owned_key(segments: &[&str]) -> bool {
    match segments {
        ["model_providers"] | ["model_providers", _] => true,
        ["model_providers", _, field, ..] => PROVIDER_ENDPOINT_AND_LOGIN_FIELDS.contains(field),
        ["profiles", _, rest @ ..] if !rest.is_empty() => is_gateway_owned_key(rest),
        [root, ..] => ENDPOINT_AND_LOGIN_KEYS.contains(root),
        [] => false,
    }
}

#[derive(Serialize)]
struct ApiKeyAuth<'a> {
    auth_mode: &'static str,
    #[serde(rename = "OPENAI_API_KEY")]
    openai_api_key: &'a str,
}

/// Writes `auth.json` signing Codex in with the gateway key, readable by its owner only. Copying
/// the user's own `auth.json` instead would send their ChatGPT sign-in to the gateway.
pub fn write_gateway_auth(codex_home: &Path, api_key: &str) -> Result<(), CodexHomeError> {
    let auth = ApiKeyAuth {
        auth_mode: "apikey",
        openai_api_key: api_key,
    };
    Ok(write_json_private(&codex_home.join("auth.json"), &auth)?)
}

/// What a gateway home is made from.
#[derive(Debug, Clone, Copy)]
pub struct GatewayHomeSpec<'a> {
    /// Liftgate's state root.
    pub state_root: &'a Path,
    /// The user's own Codex home.
    pub native_home: &'a Path,
    /// The gateway's base URL with its provider route, without a launch scope.
    pub endpoint: &'a str,
    /// The gateway key, or the placeholder a keyless gateway accepts.
    pub api_key: &'a str,
    /// The profile named on the command line (`-p`), if any.
    pub profile: Option<&'a str>,
}

/// A prepared gateway home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayHome {
    /// The directory to run Codex with as `CODEX_HOME`.
    pub home: PathBuf,
    /// The user's own Codex home, absolute.
    pub native_home: PathBuf,
}

/// Creates or refreshes the gateway home for `spec`.
pub fn prepare(spec: &GatewayHomeSpec<'_>) -> Result<GatewayHome, CodexHomeError> {
    let native = std::path::absolute(spec.native_home)
        .map_err(|source| io_error(spec.native_home, source))?;
    let homes = spec.state_root.join(HOMES_DIR);
    let home = homes.join(home_id(&native, spec.endpoint));
    // Never write a credential through a link put in place of these directories.
    if is_redirected(&[&homes, &home]) {
        return Err(CodexHomeError::RedirectedHome { path: home });
    }
    create_private_dir_all(&home)?;
    let home = dunce::canonicalize(&home).map_err(|source| io_error(&home, source))?;

    let native_config = read_config(&native.join(CONFIG_FILE))?.unwrap_or_default();
    let profile = spec
        .profile
        .or_else(|| native_config.get("profile").and_then(Value::as_str))
        .map(str::to_owned);
    // Codex may have rewritten its own copy in a way this reader rejects; start over then.
    let previous = read_config(&home.join(CONFIG_FILE))
        .ok()
        .flatten()
        .unwrap_or_default();
    let base_v1 = format!("{}/v1", spec.endpoint.trim_end_matches('/'));
    write_config(
        &home.join(CONFIG_FILE),
        &gateway_config(native_config, previous, &base_v1),
    )?;
    if let Some(name) = profile.as_deref().filter(|name| is_profile_file_stem(name)) {
        copy_profile_file(&native, &home, name)?;
    }
    write_gateway_auth(&home, spec.api_key)?;
    for (name, kind) in SHARED {
        let source = native.join(name);
        if kind == Shared::HistoryDir {
            create_private_dir_all(&source)?;
        }
        share(&source, &home.join(name), kind)?;
    }
    Ok(GatewayHome {
        home,
        native_home: native,
    })
}

/// One home per Codex home and endpoint. The key is left out, so a new key replaces the old one
/// in place instead of leaving it behind in another directory.
fn home_id(native: &Path, endpoint: &str) -> String {
    let mut digest = Sha256::new();
    for part in [native.as_os_str().as_encoded_bytes(), endpoint.as_bytes()] {
        digest.update(part.len().to_le_bytes());
        digest.update(part);
    }
    let mut id = String::with_capacity(32);
    for byte in digest.finalize().iter().take(16) {
        let _ = write!(id, "{byte:02x}");
    }
    id
}

/// `Ok(None)` when the file does not exist.
fn read_config(path: &Path) -> Result<Option<Table>, CodexHomeError> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(io_error(path, source)),
    };
    let mut text = String::new();
    file.take(MAX_CONFIG_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .map_err(|source| io_error(path, source))?;
    if text.len() > MAX_CONFIG_BYTES {
        return Err(CodexHomeError::ConfigTooLarge {
            path: path.to_owned(),
            limit: MAX_CONFIG_BYTES,
        });
    }
    text.parse()
        .map(Some)
        .map_err(|_| CodexHomeError::InvalidConfig {
            path: path.to_owned(),
        })
}

fn write_config(path: &Path, config: &Table) -> Result<(), CodexHomeError> {
    let text = toml::to_string(config).map_err(|source| CodexHomeError::RenderConfig {
        path: path.to_owned(),
        source,
    })?;
    Ok(write_private(path, text.as_bytes())?)
}

fn strip_gateway_owned(table: &mut Table) {
    table.retain(|key, _| !is_gateway_owned_key(&[key]));
}

/// The user's configuration with the gateway's provider, endpoint and login in place of theirs,
/// keeping what Codex recorded in `previous`, the home's earlier copy, that the user's own
/// configuration does not set.
fn gateway_config(mut config: Table, previous: Table, base_v1: &str) -> Table {
    strip_gateway_owned(&mut config);
    if let Some(Value::Table(profiles)) = config.get_mut("profiles") {
        for (_, profile) in profiles.iter_mut() {
            if let Value::Table(profile) = profile {
                strip_gateway_owned(profile);
            }
        }
    }
    for (name, recorded) in previous {
        if !CODEX_RECORDED_TABLES.contains(&name.as_str()) {
            continue;
        }
        let Value::Table(recorded) = recorded else {
            continue;
        };
        if let Value::Table(own) = config
            .entry(name)
            .or_insert_with(|| Value::Table(Table::new()))
        {
            for (key, value) in recorded {
                own.entry(key).or_insert(value);
            }
        }
    }
    let provider = Table::from_iter([
        ("name".to_owned(), Value::from("Liftgate")),
        ("base_url".to_owned(), Value::from(base_v1)),
        ("wire_api".to_owned(), Value::from("responses")),
        ("env_key".to_owned(), Value::from(GATEWAY_KEY_ENV)),
        ("requires_openai_auth".to_owned(), Value::from(false)),
    ]);
    // A thread saved under the built-in `openai` provider reaches the gateway through
    // `openai_base_url` and the API-key login; every other thread uses `agy`.
    config.extend([
        ("model_provider".to_owned(), Value::from("agy")),
        ("openai_base_url".to_owned(), Value::from(base_v1)),
        ("cli_auth_credentials_store".to_owned(), Value::from("file")),
        ("forced_login_method".to_owned(), Value::from("api")),
        (
            "model_providers".to_owned(),
            Value::Table(Table::from_iter([(
                "agy".to_owned(),
                Value::Table(provider),
            )])),
        ),
    ]);
    config
}

/// Profile files are named after the profile, so only a plain file stem is looked up.
fn is_profile_file_stem(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

/// A profile kept in a file of its own (`<name>.config.toml`) is copied without its endpoint and
/// login. Profiles in `[profiles.<name>]` are already in `config.toml`.
fn copy_profile_file(native: &Path, home: &Path, name: &str) -> Result<(), CodexHomeError> {
    let file = format!("{name}.config.toml");
    let target = home.join(&file);
    match read_config(&native.join(&file))? {
        Some(mut profile) => {
            strip_gateway_owned(&mut profile);
            write_config(&target, &profile)
        }
        None => Ok(remove_if_exists(&target)?),
    }
}

/// Links `link` to `target`. An entry Codex created in the gateway home before the user's own
/// home had one is kept as it is: replacing it could lose what Codex wrote there. A link whose
/// target is gone is removed, so Codex can create the entry again instead of failing on it.
fn share(target: &Path, link: &Path, kind: Shared) -> Result<(), CodexHomeError> {
    let wanted = match kind {
        Shared::HistoryDir | Shared::Log => true,
        Shared::Dir | Shared::File => target.exists(),
    };
    match fs::symlink_metadata(link) {
        Ok(meta) if meta.is_symlink() => {
            if wanted && links_to(link, target) {
                return Ok(());
            }
            remove_link(link, kind).map_err(|source| io_error(link, source))?;
        }
        Ok(_) => return Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(source) => return Err(io_error(link, source)),
    }
    if wanted {
        create_link(target, link, kind)
    } else {
        Ok(())
    }
}

fn links_to(link: &Path, target: &Path) -> bool {
    fs::read_link(link).is_ok_and(|points_to| points_to == target)
        || matches!(
            (dunce::canonicalize(link), dunce::canonicalize(target)),
            (Ok(a), Ok(b)) if a == b
        )
}

/// Windows removes a directory link (a junction or a symbolic link) as a directory.
fn remove_link(link: &Path, kind: Shared) -> io::Result<()> {
    if cfg!(windows) && kind.is_dir() {
        fs::remove_dir(link)
    } else {
        fs::remove_file(link)
    }
}

#[cfg(unix)]
fn create_link(target: &Path, link: &Path, _kind: Shared) -> Result<(), CodexHomeError> {
    std::os::unix::fs::symlink(target, link).map_err(|source| io_error(link, source))
}

#[cfg(windows)]
fn create_link(target: &Path, link: &Path, kind: Shared) -> Result<(), CodexHomeError> {
    const ERROR_PRIVILEGE_NOT_HELD: i32 = 1314;
    let linked = if kind.is_dir() {
        junction::create(target, link)
    } else {
        std::os::windows::fs::symlink_file(target, link)
    };
    match linked {
        // Without the right to create symbolic links the file stays unshared, as it was before.
        Err(err) if !kind.is_dir() && err.raw_os_error() == Some(ERROR_PRIVILEGE_NOT_HELD) => {
            Ok(())
        }
        linked => linked.map_err(|source| io_error(link, source)),
    }
}

#[cfg(test)]
mod tests;
