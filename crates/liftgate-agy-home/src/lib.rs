//! A home of its own for each Antigravity CLI (`agy`) instance, which gives it a sign-in of its
//! own.
//!
//! `agy` keeps its Google sign-in in the system credential store under one fixed entry (the
//! macOS login keychain, the Linux Secret Service, the Windows Credential Manager) and falls
//! back to a file under `~/.gemini/antigravity-cli`. `--gemini-dir` moves neither, so instances
//! told apart only by it share the user's own sign-in, and signing one of them in replaces it.
//! An isolated instance therefore runs every `agy` process (`acp`, `acp --login`, `usage`) with
//! its state directory as `HOME`, where `agy` keeps its data (`.gemini`) and its sign-in:
//!
//! - **macOS** finds keychains through `HOME`, so the home gets a keychain of its own,
//!   [`KEYCHAIN`], as its only and default keychain. `agy` then never reaches the user's
//!   keychains, and never finds the default keychain missing, which makes macOS offer to reset
//!   the user's keychain. The keychain has no password and never locks by itself: the home's
//!   owner-only permissions protect it, as they protect `agy`'s own token file.
//! - **Linux**: its session bus address connects nowhere (`disabled:`), so `agy` reaches no
//!   keyring, not even the user's own through the bus D-Bus libraries look for at
//!   `$XDG_RUNTIME_DIR/bus` when no address is set, and keeps the sign-in in its file under
//!   `HOME`.
//! - **Windows** keeps one Credential Manager per account whatever `HOME` says, so an instance
//!   cannot sign in on its own there: [`ISOLATES_SIGN_IN`] is false.
//!
//! Nothing here reads, copies or inspects a credential: `agy` saves its own sign-in in the home
//! it is given. The user's own `agy` keeps its `HOME`, its data and its sign-in.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
mod keychain;

/// Whether running `agy` in a home of its own also gives it a sign-in of its own here.
pub const ISOLATES_SIGN_IN: bool = cfg!(any(target_os = "macos", target_os = "linux"));

/// The home's own keychain (macOS), relative to the home.
pub const KEYCHAIN: &str = "Library/Keychains/liftgate-agy.keychain-db";

/// Variables an isolated `agy` must not inherit: the user's XDG base directories would share
/// their settings and caches with it.
#[cfg(target_os = "linux")]
const INHERITED: &[&str] = &[
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "XDG_CACHE_HOME",
];
/// The session bus would hand an isolated `agy` the user's keyring. Unset, its address is
/// looked up again (`$XDG_RUNTIME_DIR/bus`, X11), so it is set to one that connects nowhere.
#[cfg(target_os = "linux")]
const NO_SESSION_BUS: &[(&str, &str)] = &[("DBUS_SESSION_BUS_ADDRESS", "disabled:")];
#[cfg(not(target_os = "linux"))]
const NO_SESSION_BUS: &[(&str, &str)] = &[];
/// Variables an isolated `agy` must not inherit: the user's XDG base directories would share
/// their settings and caches with it, and a fixed CoreFoundation home would point it back at the
/// user's preferences.
#[cfg(target_os = "macos")]
const INHERITED: &[&str] = &[
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "XDG_CACHE_HOME",
    "CFFIXED_USER_HOME",
];
/// Variables an isolated `agy` must not inherit: the user's XDG base directories would share
/// their settings and caches with it.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
const INHERITED: &[&str] = &[
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "XDG_CACHE_HOME",
];

/// The home one isolated `agy` instance runs in: its state directory.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AgyHome {
    dir: PathBuf,
}

/// How an isolated `agy` process changes the environment it inherits: `remove` first, then
/// `set`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HomeEnv {
    pub remove: &'static [&'static str],
    pub set: Vec<(&'static str, OsString)>,
}

/// A home that could not be made ready for `agy`.
#[derive(Debug, thiserror::Error)]
pub enum HomeError {
    #[error("failed to create the agy home `{}`", path.display())]
    Dir {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("`security {action}` did not finish for the agy home's keychain")]
    Security {
        action: &'static str,
        #[source]
        source: io::Error,
    },
    #[error("`security {action}` failed for the agy home's keychain ({})", exit_label(*code))]
    SecurityExit {
        action: &'static str,
        code: Option<i32>,
    },
}

fn exit_label(code: Option<i32>) -> String {
    code.map_or_else(
        || "terminated by a signal".to_owned(),
        |code| format!("exit status {code}"),
    )
}

impl AgyHome {
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The environment of every `agy` process of the instance.
    #[must_use]
    pub fn env(&self) -> HomeEnv {
        let home = ("HOME", self.dir.clone().into_os_string());
        let bus = NO_SESSION_BUS.iter().map(|&(k, v)| (k, OsString::from(v)));
        HomeEnv {
            remove: INHERITED,
            set: std::iter::once(home).chain(bus).collect(),
        }
    }

    /// Makes the home ready for `agy`: the directory, owner-only on Unix, and on macOS the home's
    /// own keychain, created once and unlocked again after a restart locked it. Blocking: call it
    /// off the async workers. Safe to repeat, also while another process prepares the same home.
    pub fn prepare(&self) -> Result<(), HomeError> {
        create_private_dir(&self.dir)?;
        #[cfg(target_os = "macos")]
        keychain::prepare(&self.dir)?;
        Ok(())
    }
}

fn create_private_dir(dir: &Path) -> Result<(), HomeError> {
    let failed = |source| HomeError::Dir {
        path: dir.to_path_buf(),
        source,
    };
    std::fs::create_dir_all(dir).map_err(failed)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(failed)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        std::env::temp_dir().join(format!(
            "liftgate-agy-home-{label}-{}-{nanos}",
            std::process::id()
        ))
    }

    #[test]
    fn agy_sees_only_the_home() {
        let env = AgyHome::new("/state/providers/agy-2").env();
        assert!(
            env.set
                .contains(&("HOME", OsString::from("/state/providers/agy-2")))
        );
        for key in [
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_CACHE_HOME",
        ] {
            assert!(env.remove.contains(&key), "{key}");
        }
        assert!(!env.remove.contains(&"HOME"));
        // Set, not removed: unset, D-Bus libraries would find the user's own bus.
        #[cfg(target_os = "linux")]
        assert!(
            env.set
                .contains(&("DBUS_SESSION_BUS_ADDRESS", OsString::from("disabled:")))
        );
    }

    #[test]
    fn preparing_makes_an_owner_only_home_and_repeats() {
        let root = scratch("dir");
        let home = AgyHome::new(root.join("agy-2"));
        home.prepare().unwrap();
        home.prepare().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(home.dir()).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
