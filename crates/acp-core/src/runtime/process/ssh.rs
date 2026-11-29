//! Backend-neutral OpenSSH command construction, AskPass, and cleanup.

use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
#[cfg(unix)]
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};

pub const REMOTE_SSH_CONNECT_TIMEOUT_SECS: u64 = 5;
const REMOTE_SSH_SERVER_ALIVE_INTERVAL_SECS: u64 = 15;
const REMOTE_SSH_SERVER_ALIVE_COUNT_MAX: u64 = 4;
const KODEX_SSH_ASKPASS_ENV: &str = "KODEX_SSH_ASKPASS";
const KODEX_SSH_ASKPASS_PASSWORD_ENV: &str = "KODEX_SSH_ASKPASS_PASSWORD";

/// Build the common OpenSSH options used by managed remote processes.
///
/// Password mode permits one AskPass prompt; otherwise BatchMode is enforced.
/// Multiplexing is opt-in because long-lived transport processes normally own
/// an independent SSH connection.
pub fn remote_ssh_base_args(has_password: bool, use_multiplex: bool) -> Vec<String> {
    let mut args = vec![
        "-o".to_string(),
        "ExitOnForwardFailure=yes".to_string(),
        "-o".to_string(),
    ];
    if has_password {
        args.push("NumberOfPasswordPrompts=1".to_string());
    } else {
        args.push("BatchMode=yes".to_string());
    }
    args.extend([
        "-o".to_string(),
        format!("ConnectTimeout={REMOTE_SSH_CONNECT_TIMEOUT_SECS}"),
        "-o".to_string(),
        format!("ServerAliveInterval={REMOTE_SSH_SERVER_ALIVE_INTERVAL_SECS}"),
        "-o".to_string(),
        format!("ServerAliveCountMax={REMOTE_SSH_SERVER_ALIVE_COUNT_MAX}"),
    ]);
    if use_multiplex {
        args.extend(ssh_multiplex_args());
    } else {
        args.extend(ssh_disable_multiplex_args());
    }
    args
}

/// Build arguments for an independent SSH process running a remote command.
pub fn build_remote_ssh_execution_args(
    ssh_target: &str,
    ssh_port: Option<u16>,
    remote_command: String,
    has_password: bool,
) -> Vec<String> {
    let mut args = remote_ssh_base_args(has_password, false);
    if let Some(ssh_port) = ssh_port {
        args.push("-p".to_string());
        args.push(ssh_port.to_string());
    }
    args.extend([ssh_target.to_string(), remote_command]);
    args
}

/// Configure the current Kodex executable as a non-interactive SSH AskPass.
///
/// The password is passed only through the child environment consumed by the
/// AskPass entry point; it is not added to the command line.
pub fn configure_ssh_askpass(command: &mut Command, password: &str) -> anyhow::Result<()> {
    let askpass = std::env::current_exe()?;
    command
        .env("SSH_ASKPASS", askpass)
        .env("SSH_ASKPASS_REQUIRE", "force")
        .env("DISPLAY", "kodex")
        .env(KODEX_SSH_ASKPASS_ENV, "1")
        .env(KODEX_SSH_ASKPASS_PASSWORD_ENV, password);
    Ok(())
}

/// Build a remote shell command that terminates the PID-file process group.
pub fn build_remote_process_cleanup_command(remote_process_pid_file: &str) -> String {
    [
        format!(
            "kodex_agent_pid_file={};",
            shell_quote_single(remote_process_pid_file)
        ),
        "if [ -f \"$kodex_agent_pid_file\" ]; then".to_string(),
        "kodex_agent_pid=$(cat \"$kodex_agent_pid_file\" 2>/dev/null || true);".to_string(),
        "case \"$kodex_agent_pid\" in ''|*[!0-9]*) rm -f \"$kodex_agent_pid_file\" 2>/dev/null || true; exit 0;; esac;".to_string(),
        "kill -TERM \"-$kodex_agent_pid\" 2>/dev/null || kill -TERM \"$kodex_agent_pid\" 2>/dev/null || true;".to_string(),
        "sleep 0.3;".to_string(),
        "kill -KILL \"-$kodex_agent_pid\" 2>/dev/null || kill -KILL \"$kodex_agent_pid\" 2>/dev/null || true;".to_string(),
        "rm -f \"$kodex_agent_pid_file\" 2>/dev/null || true;".to_string(),
        "fi".to_string(),
    ]
    .join(" ")
}

/// Run remote PID-file process-group cleanup over a fresh SSH connection.
///
/// Callers that need exactly-once behavior can combine this helper with an
/// `AtomicBool` and [`crate::runtime::ShutdownSignal::register_cleanup_hook`].
pub fn run_remote_process_cleanup(
    ssh_command: &Path,
    ssh_target: &str,
    ssh_port: Option<u16>,
    ssh_password: Option<&str>,
    remote_process_pid_file: &str,
) -> anyhow::Result<ExitStatus> {
    let has_password = ssh_password.is_some();
    let remote_command = build_remote_process_cleanup_command(remote_process_pid_file);
    let args = build_remote_ssh_execution_args(ssh_target, ssh_port, remote_command, has_password);
    let mut command = super::spawn_command(ssh_command, &args);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(password) = ssh_password {
        configure_ssh_askpass(&mut command, password)?;
    }
    super::hide_console_window(&mut command);
    Ok(command.status()?)
}

pub(crate) fn shell_quote_single(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn ssh_disable_multiplex_args() -> Vec<String> {
    vec![
        "-o".to_string(),
        "ControlMaster=no".to_string(),
        "-o".to_string(),
        "ControlPath=none".to_string(),
        "-o".to_string(),
        "ControlPersist=no".to_string(),
    ]
}

#[cfg(unix)]
fn ssh_multiplex_args() -> Vec<String> {
    let Some(control_path) = ssh_control_path_template() else {
        return Vec::new();
    };
    vec![
        "-o".to_string(),
        "ControlMaster=auto".to_string(),
        "-o".to_string(),
        "ControlPersist=300".to_string(),
        format!("ControlPath={control_path}"),
    ]
}

#[cfg(not(unix))]
fn ssh_multiplex_args() -> Vec<String> {
    Vec::new()
}

#[cfg(unix)]
fn ssh_control_path_template() -> Option<String> {
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let dir = PathBuf::from(home).join(".kodex").join("ssh-control");
        if fs::create_dir_all(&dir).is_ok() {
            let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
            let path = dir.join("%C");
            let path = path.to_string_lossy().into_owned();
            if path.len() < 95 {
                return Some(path);
            }
        }
    }

    let user = std::env::var("USER")
        .ok()
        .map(|value| sanitize_control_path_part(&value))
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "user".into());
    Some(format!("/tmp/kodex-ssh-{user}-%C"))
}

#[cfg(unix)]
fn sanitize_control_path_part(value: &str) -> String {
    value
        .chars()
        .filter_map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
                Some(ch)
            } else {
                None
            }
        })
        .take(32)
        .collect()
}
