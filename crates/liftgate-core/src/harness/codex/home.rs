//! A Codex launch needs a *default* provider, not a thread/resume override. Keep the
//! gateway login apart from the native login while exposing the original thread history.
use std::fs::{self, File};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};

use crate::error::CliError;
use crate::state::{StatePaths, ensure_private_dir, write_file_atomic};

pub(super) fn source_home() -> Result<PathBuf, CliError> {
    let source = std::env::var_os("LIFTGATE_CODEX_SOURCE_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .map_or_else(crate::desktop::native_codex_home, Ok)?;
    std::path::absolute(&source).map_err(|source_err| CliError::StateIo {
        path: source,
        source: source_err,
    })
}

fn config(path: &Path) -> Result<toml::Table, CliError> {
    let fail = |source| CliError::StateIo {
        path: path.to_owned(),
        source,
    };
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(toml::Table::new()),
        Err(e) => return Err(fail(e)),
    };
    let mut buf = String::new();
    const LIMIT: u64 = 4 * 1024 * 1024;
    file.take(LIMIT + 1)
        .read_to_string(&mut buf)
        .map_err(fail)?;
    if buf.len() as u64 > LIMIT {
        return Err(CliError::ConfigFileTooLarge {
            path: path.to_owned(),
            limit: LIMIT,
        });
    }
    buf.parse().map_err(|_| {
        fail(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid Codex configuration (contents not logged)",
        ))
    })
}

/// Different gateway routes and logins never overwrite one another's auth.
/// The launch ID and catalog are per-process, not persisted in this shared file.
pub(super) fn prepare(
    paths: &StatePaths,
    native: &Path,
    endpoint: &str,
    key: &str,
    args: &[String],
) -> Result<PathBuf, CliError> {
    let mut base = config(&native.join("config.toml"))?;
    let args = liftgate_harness::args_util::slice_before_double_dash(args);
    let profile = args
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, s)| match s.as_str() {
            "--profile" | "-p" => args.get(i + 1).map(String::as_str),
            _ => s.strip_prefix("--profile=").or_else(|| {
                s.strip_prefix("-p=")
                    .or_else(|| s.strip_prefix("-p").filter(|s| !s.is_empty()))
            }),
        });
    // Keep the user's selected v2 profile, but don't import its provider or credentials.
    let sanitized = |mut table: toml::Table| {
        for name in [
            "model_provider",
            "model_providers",
            "openai_base_url",
            "chatgpt_base_url",
            "forced_chatgpt_workspace_id",
            "cli_auth_credentials_store",
            "forced_login_method",
            "profile",
            "profiles",
        ] {
            table.remove(name);
        }
        table
    };
    base = sanitized(base);
    base.insert("model_provider".into(), "agy".into());
    base.insert("cli_auth_credentials_store".into(), "file".into());
    base.insert("forced_login_method".into(), "api".into());
    // Processes Codex starts without the original -c flags must still never use
    // OpenAI's default endpoint with the gateway login.
    let base_v1 = format!("{}/v1", endpoint.trim_end_matches('/'));
    base.insert("openai_base_url".into(), base_v1.clone().into());
    base.insert(
        "model_providers".into(),
        toml::Table::from_iter([(
            "agy".to_owned(),
            toml::Value::Table(toml::Table::from_iter([
                ("name".to_owned(), "Liftgate".into()),
                ("base_url".to_owned(), base_v1.into()),
                ("wire_api".to_owned(), "responses".into()),
                ("env_key".to_owned(), "AGY_GATEWAY_API_KEY".into()),
                ("requires_openai_auth".to_owned(), false.into()),
            ])),
        )])
        .into(),
    );
    let base = base.to_string();
    let profile = profile
        .map(|name| {
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
            {
                return Err(CliError::StateIo {
                    path: native.to_owned(),
                    source: io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "invalid Codex profile name",
                    ),
                });
            }
            let file = format!("{name}.config.toml");
            let source = native.join(&file);
            if !source.try_exists().map_err(|e| CliError::StateIo {
                path: source.clone(),
                source: e,
            })? {
                return Err(CliError::StateIo {
                    path: source,
                    source: io::Error::new(io::ErrorKind::NotFound, "Codex profile not found"),
                });
            }
            Ok((file, sanitized(config(&source)?).to_string()))
        })
        .transpose()?;
    let mut digest = Sha256::new();
    for value in [
        native.as_os_str().as_encoded_bytes(),
        endpoint.as_bytes(),
        key.as_bytes(),
        base.as_bytes(),
        profile
            .as_ref()
            .map_or(&[][..], |(name, _)| name.as_bytes()),
        profile.as_ref().map_or(&[][..], |(_, v)| v.as_bytes()),
    ] {
        digest.update(value.len().to_le_bytes());
        digest.update(value);
    }
    let dir_name =
        liftgate_types::session_key::format_conversation_hash_hex(&digest.finalize().into());
    let home = paths.root().join("codex-cli").join(dir_name);
    // Never replace a credential or config through a redirected private profile directory.
    if crate::desktop::redirected_codex_home(&paths.root().join("codex-cli"), &home) {
        return Err(CliError::StateIo {
            path: home,
            source: io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a physical Liftgate Codex profile directory",
            ),
        });
    }
    ensure_private_dir(&home)?;
    let home =
        dunce::canonicalize(&home).map_err(|source| CliError::StateIo { path: home, source })?;
    write_file_atomic(&home.join("config.toml"), base.as_bytes(), true)?;
    if let Some((name, body)) = profile {
        write_file_atomic(&home.join(name), body.as_bytes(), true)?;
    }
    crate::desktop::write_codex_gateway_auth(&home, key)?;
    // Share history and harness assets, never the caller's auth, config or daemon socket.
    for name in [
        "sessions",
        "archived_sessions",
        "skills",
        "agents",
        "rules",
        "plugins",
        "memories",
        "AGENTS.md",
        "instructions.md",
        "session_index.jsonl",
        "history.jsonl",
    ] {
        let src = native.join(name);
        let dst = home.join(name);
        // On a fresh install Codex must be able to create its first rollout inside the link.
        if matches!(name, "sessions" | "archived_sessions") {
            ensure_private_dir(&src)?;
        }
        if !src.exists() && !name.ends_with(".jsonl") {
            continue;
        }
        #[cfg(unix)]
        let link = std::os::unix::fs::symlink(&src, &dst);
        #[cfg(windows)]
        let link = if !name.ends_with(".md") && !name.ends_with(".jsonl") {
            std::os::windows::fs::symlink_dir(&src, &dst)
        } else {
            std::os::windows::fs::symlink_file(&src, &dst)
        };
        if let Err(e) = link
            && !(e.kind() == io::ErrorKind::AlreadyExists
                && fs::read_link(&dst).is_ok_and(|p| p == src))
        {
            return Err(CliError::StateIo {
                path: dst,
                source: e,
            });
        }
    }
    Ok(home)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_threads_share_history_but_gateway_logins_and_user_credentials_do_not()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = std::env::temp_dir().join(format!("lg-resume-home-{}", uuid::Uuid::new_v4()));
        let native = root.join("native");
        let state = StatePaths::resolve(Some(root.join("state")))?;
        fs::create_dir_all(&native)?;
        let user = "model_provider = 'third-party'\n[model_providers.third-party]\nname = 'Personal'\nbase_url = 'https://example.invalid/v1'\n";
        fs::write(native.join("config.toml"), user)?;
        fs::write(native.join("auth.json"), "native login sentinel")?;
        fs::write(
            native.join("work.config.toml"),
            "model_provider='openai'\nmodel_reasoning_effort='low'\n",
        )?;
        let route = "http://127.0.0.1:9999/p/route:team";
        let home = prepare(
            &state,
            &native,
            route,
            "fixture-key",
            &["-p".into(), "work".into()],
        )?;
        let defaults = config(&home.join("config.toml"))?;
        assert_eq!(defaults["model_provider"].as_str(), Some("agy"));
        assert_eq!(
            defaults["openai_base_url"],
            defaults["model_providers"]["agy"]["base_url"]
        );
        assert_eq!(
            defaults["openai_base_url"].as_str(),
            Some("http://127.0.0.1:9999/p/route:team/v1")
        );
        assert!(defaults["model_providers"].get("third-party").is_none());
        let profile = config(&home.join("work.config.toml"))?;
        assert!(profile.get("model_provider").is_none());
        assert_eq!(profile["model_reasoning_effort"].as_str(), Some("low"));
        assert_eq!(
            dunce::canonicalize(home.join("sessions"))?,
            dunce::canonicalize(native.join("sessions"))?
        );
        assert_ne!(prepare(&state, &native, route, "different", &[])?, home);
        assert_eq!(fs::read_to_string(native.join("config.toml"))?, user);
        assert_eq!(
            fs::read_to_string(native.join("auth.json"))?,
            "native login sentinel"
        );
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
