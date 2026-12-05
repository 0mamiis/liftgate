//! The CLI's own `agy` runs for an isolated instance: making its home ready, running `agy` in it,
//! and asking `agy usage` whether a home is signed in.

use liftgate_provider_instances::AgyHome;

use super::*;

/// Cap on what `agy usage --json` may print.
const USAGE_OUTPUT_LIMIT: u64 = 1024 * 1024;
/// How long `agy usage` may take.
const USAGE_TIMEOUT: Duration = Duration::from_secs(30);

/// Makes `home` ready off the async workers: on macOS its own keychain, unlocked.
pub async fn prepare_agy_home(home: &AgyHome) -> Result<(), CliError> {
    let ready = home.clone();
    let path = home.dir().to_path_buf();
    tokio::task::spawn_blocking(move || ready.prepare())
        .await
        .map_err(|join| CliError::StateIo {
            path: path.clone(),
            source: io::Error::other(join),
        })?
        .map_err(|source| CliError::AgyHome { path, source })
}

/// The environment of an `agy` child: the one every `agy` gets, and in `home` that home's.
pub fn configure_agy_env(cmd: &mut Command, proxy: Option<&ProxyUrl>, home: Option<&AgyHome>) {
    configure_acp_child_env(cmd, proxy);
    if let Some(home) = home {
        let env = home.env();
        for key in env.remove {
            cmd.env_remove(key);
        }
        for (key, value) in env.set {
            cmd.env(key, value);
        }
    }
}

/// Whether `agy usage --json` answers with the quota of a signed-in account, in `home` or in the
/// user's own state. agy has no sign-in status command, and this is the check that never starts
/// a sign-in: `agy -p /usage` opens one when signed out.
pub async fn agy_usage_answers(
    agy_bin: &Path,
    proxy: Option<&ProxyUrl>,
    home: Option<&AgyHome>,
) -> Result<bool, CliError> {
    if let Some(home) = home {
        prepare_agy_home(home).await?;
    }
    let cwd = liftgate_server::platform::prepare_isolated_session_cwd(None)
        .map_or_else(|_| std::env::temp_dir(), |(_, canonical)| canonical);
    let mut cmd = Command::new(agy_bin);
    cmd.args(liftgate_provider_quota::AGY_USAGE_ARGS)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    configure_agy_env(&mut cmd, proxy, home);
    suppress_windows_console(&mut cmd);
    let Ok(mut child) = cmd.spawn() else {
        return Ok(false);
    };
    let mut out = Vec::new();
    let finished = async {
        if let Some(stdout) = child.stdout.take() {
            stdout
                .take(USAGE_OUTPUT_LIMIT)
                .read_to_end(&mut out)
                .await?;
        }
        child.wait().await
    };
    let succeeded = matches!(
        timeout(USAGE_TIMEOUT, finished).await,
        Ok(Ok(status)) if status.success()
    );
    Ok(succeeded
        && liftgate_provider_quota::parse_agy_usage(&String::from_utf8_lossy(&out)).is_ok())
}

/// Whether `agy` finds a sign-in in a new, empty home made ready like an instance's. It must
/// not: that is what shows, for this computer and this `agy`, that a sign-in stays in the home
/// it was made in, and that the user's own sign-in is out of an instance's reach.
pub async fn a_new_agy_home_is_signed_in(
    state_paths: &StatePaths,
    agy_bin: &Path,
    proxy: Option<&ProxyUrl>,
) -> Result<bool, CliError> {
    let dir = state_paths
        .root()
        .join("tmp")
        .join(format!("agy-home-check-{}", Uuid::new_v4().simple()));
    let answered = agy_usage_answers(agy_bin, proxy, Some(&AgyHome::new(&dir))).await;
    let _ = tokio::fs::remove_dir_all(&dir).await;
    answered
}
