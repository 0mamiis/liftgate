//! Pi (`pi`) CLI invocation classification and flag conflict detection.

use std::ffi::OsString;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PiInvocationKind {
    /// Non-session CLI subcommands (`auth`, `install`, `remove`, `uninstall`, `update`, `list`,
    /// `config`, `mcp`, `--help`, `--version`, `--export`) executed directly without starting
    /// Liftgate or injecting ephemeral extensions.
    DirectPassthrough,
    /// Interactive TUI, `-p`/`--print`, `--mode json|rpc|text`, `--resume`, `--continue`,
    /// `--fork`, or `--list-models` routed through Liftgate.
    GatewaySession,
}

/// Classifies `pi` passthrough arguments so help/version/package/auth subcommands never boot the
/// gateway daemon.
#[must_use]
pub fn classify_pi_invocation(passthrough_args: &[String]) -> PiInvocationKind {
    for arg in passthrough_args {
        if arg == "--" {
            break;
        }
        if matches!(
            arg.as_str(),
            "-h" | "--help" | "-v" | "--version" | "--export"
        ) || arg.starts_with("--export=")
        {
            return PiInvocationKind::DirectPassthrough;
        }
    }

    let first_non_agent_dir = first_subcommand_after_agent_dir(passthrough_args);
    if let Some(sub) = first_non_agent_dir
        && matches!(
            sub,
            "auth" | "install" | "remove" | "uninstall" | "update" | "list" | "config" | "mcp"
        )
    {
        return PiInvocationKind::DirectPassthrough;
    }

    PiInvocationKind::GatewaySession
}

fn first_subcommand_after_agent_dir(args: &[String]) -> Option<&str> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--" {
            return None;
        }
        if arg == "--agent-dir" {
            let _ = iter.next();
            continue;
        }
        if arg.starts_with("--agent-dir=") || arg == "--offline" {
            continue;
        }
        if arg.starts_with('-') {
            return None;
        }
        return Some(arg.as_str());
    }
    None
}

/// `true` when `passthrough_args` already specifies `--provider`.
#[must_use]
pub fn pi_args_specify_provider(passthrough_args: &[String]) -> bool {
    for arg in passthrough_args {
        if arg == "--" {
            break;
        }
        if arg == "--provider" || arg.starts_with("--provider=") {
            return true;
        }
    }
    false
}

/// `true` when `passthrough_args` already specifies `--model` (note: `--models` only configures
/// `Ctrl+P` cycling patterns and does not satisfy Pi's `--provider requires --model` check).
#[must_use]
pub fn pi_args_specify_model(passthrough_args: &[String]) -> bool {
    for arg in passthrough_args {
        if arg == "--" {
            break;
        }
        if arg == "--model" || arg.starts_with("--model=") {
            return true;
        }
    }
    false
}

/// `true` when an explicit `--model <value>` in `passthrough_args` already embeds `<provider>/<id>`.
#[must_use]
pub fn pi_explicit_model_includes_provider(passthrough_args: &[String]) -> bool {
    let mut iter = passthrough_args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--" {
            break;
        }
        if arg == "--model" {
            if let Some(val) = iter.next()
                && val.contains('/')
            {
                return true;
            }
        } else if let Some(val) = arg.strip_prefix("--model=")
            && val.contains('/')
        {
            return true;
        }
    }
    false
}

/// `true` when `passthrough_args` explicitly selects or disables tools or extensions, in which
/// case `lg pi` leaves tool flags untouched instead of injecting `--tools +codemode`.
#[must_use]
pub fn pi_args_specify_tools_or_disable_extensions(passthrough_args: &[String]) -> bool {
    for arg in passthrough_args {
        if arg == "--" {
            break;
        }
        if matches!(
            arg.as_str(),
            "--tools"
                | "-t"
                | "--exclude-tools"
                | "-xt"
                | "--no-tools"
                | "-nt"
                | "--no-builtin-tools"
                | "-nbt"
                | "--no-extensions"
                | "-ne"
        ) || arg.starts_with("--tools=")
            || arg.starts_with("--exclude-tools=")
        {
            return true;
        }
    }
    false
}

/// Rewrites `lg pi continue` / `lg pi resume [id|--last]` into Pi's native `--continue`,
/// `--resume` (interactive picker), and `--session <id|path>` flags.
pub fn rewrite_pi_session_aliases(child_args: &mut Vec<OsString>) {
    let is_alias = matches!(
        child_args.first().and_then(|s| s.to_str()),
        Some("resume" | "continue")
    );
    if !is_alias {
        return;
    }
    let tail = child_args.split_off(1);
    let first_owned = child_args.pop().unwrap_or_default();
    let Some(first) = first_owned.to_str() else {
        return;
    };
    let second = tail.first().and_then(|s| s.to_str());
    match first {
        "continue" => {
            if !matches!(second, Some("-h" | "--help")) {
                child_args.push(OsString::from("--continue"));
            }
            child_args.extend(tail);
        }
        "resume" => match second {
            Some("-h" | "--help") => {
                child_args.extend(tail);
            }
            None => {
                child_args.push(OsString::from("--resume"));
            }
            Some("--last") => {
                child_args.push(OsString::from("--continue"));
                if let Some(after_last) = tail.get(1..) {
                    child_args.extend_from_slice(after_last);
                }
            }
            Some(target) if !target.starts_with('-') => {
                child_args.push(OsString::from("--session"));
                child_args.push(OsString::from(target));
                if let Some(after_target) = tail.get(1..) {
                    child_args.extend_from_slice(after_target);
                }
            }
            _ => {
                child_args.push(OsString::from("--resume"));
                child_args.extend(tail);
            }
        },
        _ => {}
    }
}
