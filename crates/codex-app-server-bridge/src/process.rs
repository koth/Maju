use crate::rpc::{IncomingMessage, RpcClient};
use acp_core::ShutdownSignal;
use acp_core::runtime::process::lifecycle::{
    ChildGuard, configure_process_group, kill_child_handle,
};
use acp_core::runtime::process::stdio::{
    StdinKeepalive, StdioLineIo, spawn_stderr_collector, trim_line_ending,
};
use acp_core::runtime::process::{apply_process_cwd_and_pwd, hide_console_window, spawn_command};
use anyhow::{Context, anyhow};
use futures::StreamExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use tokio::sync::watch;

const EXIT_POLL_INTERVAL: Duration = Duration::from_millis(40);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessExit {
    pub code: Option<i32>,
    pub detail: String,
}

/// One owned native Codex app-server process and its initialized transport.
/// The session runtime owns exactly one of these; helper threads use the same
/// process but never create a second global host.
pub struct CodexProcess {
    rpc: RpcClient,
    incoming_rx: mpsc::Receiver<IncomingMessage>,
    exit_rx: watch::Receiver<Option<ProcessExit>>,
    stderr_rx: mpsc::Receiver<String>,
    guard: Option<ChildGuard>,
    stdin_keepalive: Option<StdinKeepalive>,
    binary: PathBuf,
    pid: Option<u32>,
    codex_version: String,
}

impl CodexProcess {
    /// Spawn `codex app-server --stdio` in the workspace with the prepared
    /// environment. Python/Node wrappers are intentionally unsupported here;
    /// the managed artifact is the native CLI.
    pub fn spawn(
        binary: &Path,
        workspace_root: &str,
        env: &[(String, String)],
        extra_args: &[String],
        shutdown_signal: ShutdownSignal,
    ) -> anyhow::Result<Self> {
        if !binary.is_file() {
            return Err(anyhow!(
                "managed Codex binary is missing at {}; reinstall the matching Codex CLI",
                binary.display()
            ));
        }
        let mut args = vec!["app-server".into(), "--stdio".into()];
        args.extend(extra_args.iter().cloned());
        let mut command = spawn_command(binary, &args);
        apply_process_cwd_and_pwd(&mut command, Path::new(workspace_root));
        for (name, value) in env {
            command.env(name, value);
        }
        add_binary_dir_to_path(&mut command, binary);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        hide_console_window(&mut command);
        configure_process_group(&mut command);

        let child = command.spawn().with_context(|| {
            format!(
                "failed to spawn Codex app-server {} in {}",
                binary.display(),
                workspace_root
            )
        })?;
        Self::from_child(child, binary, shutdown_signal)
    }

    /// Spawn the same stdio protocol through an authenticated SSH channel.
    /// No remote RPC listener is opened; only configured BYOK `-R` forwards
    /// are added to the SSH command.
    pub fn spawn_remote(
        ssh: &acp_core::RemoteSshSessionConfig,
        binary: &str,
        env: &[(String, String)],
        extra_args: &[String],
        shutdown_signal: ShutdownSignal,
    ) -> anyhow::Result<Self> {
        use acp_core::runtime::process::ssh::{
            build_remote_ssh_execution_args, configure_ssh_askpass,
        };

        let remote_binary = shell_words::split(binary)
            .ok()
            .and_then(|parts| parts.into_iter().next())
            .unwrap_or_else(|| binary.to_string());
        let remote_command =
            remote_app_server_command(&ssh.remote_workspace_root, &remote_binary, env, extra_args);

        let has_password = ssh.ssh_password.is_some();
        let mut args = build_remote_ssh_execution_args(
            &ssh.ssh_target,
            ssh.ssh_port,
            remote_command,
            has_password,
        );
        for forward in &ssh.reverse_forwards {
            let insert_at = args.len().saturating_sub(2);
            args.splice(
                insert_at..insert_at,
                [
                    "-R".to_string(),
                    format!(
                        "127.0.0.1:{}:127.0.0.1:{}",
                        forward.remote_port, forward.local_port
                    ),
                ],
            );
        }
        let ssh_program = ssh
            .ssh_command
            .as_deref()
            .map(Path::new)
            .unwrap_or_else(|| Path::new("ssh"));
        let mut command = spawn_command(ssh_program, &args);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(password) = ssh.ssh_password.as_deref() {
            configure_ssh_askpass(&mut command, password)?;
        }
        hide_console_window(&mut command);
        configure_process_group(&mut command);
        let child = command.spawn().with_context(|| {
            format!(
                "failed to spawn remote Codex app-server via {} ({})",
                ssh.ssh_target, binary
            )
        })?;
        Self::from_child(child, Path::new(binary), shutdown_signal)
    }

    fn from_child(
        mut child: std::process::Child,
        binary: &Path,
        shutdown_signal: ShutdownSignal,
    ) -> anyhow::Result<Self> {
        let pid = child.id();
        let child_stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("failed to open Codex app-server stdin"))?;
        let child_stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("failed to open Codex app-server stdout"))?;
        let child_stderr = child
            .stderr
            .take()
            .ok_or_else(|| anyhow!("failed to open Codex app-server stderr"))?;

        let stderr_rx = spawn_stderr_collector(child_stderr);
        let stdio = StdioLineIo::new(child_stdin, child_stdout);
        let (stdin_writer, mut incoming_lines, stdin_keepalive) = stdio.split();

        let (writer_tx, writer_rx) = mpsc::channel::<String>();
        let rpc = RpcClient::new(writer_tx);
        let writer_rpc = rpc.clone();
        thread::spawn(move || {
            for line in writer_rx {
                if let Err(error) = stdin_writer.send_line(line) {
                    writer_rpc.fail_all(format!("Codex app-server stdin closed: {error}"));
                    break;
                }
            }
        });

        let guard = ChildGuard::new(child, shutdown_signal.clone());
        let shared_child = guard.handle();
        let (exit_tx, exit_rx) = watch::channel(None);

        let reader_rpc = rpc.clone();
        let (incoming_tx, incoming_rx) = mpsc::channel();
        thread::spawn(move || {
            futures::executor::block_on(async move {
                while let Some(item) = incoming_lines.next().await {
                    match item {
                        Ok(line) => {
                            if incoming_tx.send(reader_rpc.handle_line(&line)).is_err() {
                                break;
                            }
                        }
                        Err(error) => {
                            let _ = incoming_tx.send(IncomingMessage::Malformed(error.to_string()));
                            break;
                        }
                    }
                }
                reader_rpc.fail_all("Codex app-server stdout closed");
            });
        });

        let monitor_rpc = rpc.clone();
        thread::spawn(move || {
            loop {
                let status = {
                    let Ok(mut guard) = shared_child.lock() else {
                        break;
                    };
                    match guard.as_mut() {
                        Some(child) => match child.try_wait() {
                            Ok(Some(status)) => Some(status),
                            Ok(None) => None,
                            Err(error) => {
                                monitor_rpc.fail_all(format!(
                                    "failed to query Codex process status: {error}"
                                ));
                                let _ = exit_tx.send(Some(ProcessExit {
                                    code: None,
                                    detail: format!("wait failed: {error}"),
                                }));
                                break;
                            }
                        },
                        // Shutdown took the child; the owning handle is closing.
                        None => break,
                    }
                };
                if let Some(status) = status {
                    let detail = format!(
                        "Codex app-server exited ({})",
                        status
                            .code()
                            .map(|code| format!("code {code}"))
                            .unwrap_or_else(|| "terminated by signal".into())
                    );
                    monitor_rpc.fail_all(detail.clone());
                    let _ = exit_tx.send(Some(ProcessExit {
                        code: status.code(),
                        detail,
                    }));
                    break;
                }
                thread::sleep(EXIT_POLL_INTERVAL);
            }
        });

        Ok(Self {
            rpc,
            incoming_rx,
            exit_rx,
            stderr_rx,
            guard: Some(guard),
            stdin_keepalive: Some(stdin_keepalive),
            binary: binary.to_path_buf(),
            pid: Some(pid),
            codex_version: String::new(),
        })
    }

    pub fn rpc(&self) -> &RpcClient {
        &self.rpc
    }

    pub fn binary(&self) -> &Path {
        &self.binary
    }

    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    pub fn next_incoming_timeout(
        &self,
        timeout: Duration,
    ) -> Result<IncomingMessage, mpsc::RecvTimeoutError> {
        self.incoming_rx.recv_timeout(timeout)
    }

    pub fn try_incoming(&self) -> Result<IncomingMessage, mpsc::TryRecvError> {
        self.incoming_rx.try_recv()
    }

    pub fn exit_receiver(&self) -> watch::Receiver<Option<ProcessExit>> {
        self.exit_rx.clone()
    }

    pub fn try_stderr(&self) -> Option<String> {
        self.stderr_rx.try_recv().ok()
    }

    pub fn shutdown(&mut self) {
        self.rpc.fail_all("Codex app-server session shut down");
        self.guard.take();
        self.stdin_keepalive.take();
    }

    /// Verify the binary reports the expected CLI version. This runs once before
    /// session initialization so a PATH-installed or stale artifact fails with
    /// an actionable message instead of a method-level protocol error.
    pub fn codex_version(&self) -> &str {
        &self.codex_version
    }

    pub fn verify_version(&mut self, expected_version: &str) -> anyhow::Result<()> {
        if expected_version.trim().is_empty() {
            return Ok(());
        }
        let mut command = spawn_command(&self.binary, &["--version".into()]);
        hide_console_window(&mut command);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let output = command
            .output()
            .with_context(|| format!("failed to run {} --version", self.binary.display()))?;
        let text = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        if !output.status.success() {
            return Err(anyhow!(
                "{} --version failed: {}",
                self.binary.display(),
                text.trim()
            ));
        }
        if let Some(version) = text
            .split_whitespace()
            .map(|token| token.trim_start_matches('v'))
            .find(|token| token.chars().next().is_some_and(|ch| ch.is_ascii_digit()))
        {
            self.codex_version = version.to_string();
        }
        if expected_version.trim().eq_ignore_ascii_case("latest") {
            if text.trim().is_empty() {
                return Err(anyhow!(
                    "Codex binary {} did not report a version",
                    self.binary.display()
                ));
            }
            tracing::info!(
                binary = %self.binary.display(),
                version = text.trim(),
                "Codex latest version accepted; initialize will validate protocol"
            );
            return Ok(());
        }
        let expected = expected_version.trim_start_matches('v');
        let matched = text
            .split_whitespace()
            .any(|token| token.trim_start_matches('v') == expected);
        if !matched {
            return Err(anyhow!(
                "Codex binary {} reports '{}', expected {}; reinstall the matching pinned Codex CLI",
                self.binary.display(),
                text.trim(),
                expected_version
            ));
        }
        Ok(())
    }
}

impl Drop for CodexProcess {
    fn drop(&mut self) {
        self.rpc.fail_all("Codex app-server process dropped");
        if let Some(guard) = self.guard.take() {
            let _ = kill_child_handle(&guard.handle());
        }
        self.stdin_keepalive.take();
    }
}

fn remote_app_server_command(
    workspace_root: &str,
    binary: &str,
    env: &[(String, String)],
    extra_args: &[String],
) -> String {
    let mut parts = vec![
        "cd".to_string(),
        shell_quote(workspace_root),
        "|| exit $?;".to_string(),
        "exec".to_string(),
    ];
    if !env.is_empty() {
        parts.push("env".to_string());
        parts.extend(
            env.iter()
                .map(|(name, value)| format!("{name}={}", shell_quote(value))),
        );
    }
    parts.push(shell_quote(binary));
    parts.push("app-server".into());
    parts.push("--stdio".into());
    parts.extend(extra_args.iter().map(|arg| shell_quote(arg)));
    parts.join(" ")
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn add_binary_dir_to_path(command: &mut std::process::Command, binary: &Path) {
    let mut paths = Vec::new();
    if let Some(parent) = binary.parent() {
        paths.push(parent.to_path_buf());
    }
    if let Some(existing) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&existing));
    }
    if let Ok(joined) = std::env::join_paths(paths) {
        command.env("PATH", joined);
    }
}

/// Trim helper shared by the probe/stdio call sites.
pub fn trim_jsonl_line(line: &mut String) {
    trim_line_ending(line);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incompatible_version_is_reported_with_expected_and_actual() {
        let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
            return;
        };
        let mut process = CodexProcess::spawn(
            Path::new(&binary),
            std::env::temp_dir().to_str().unwrap_or("/tmp"),
            &[],
            &[],
            ShutdownSignal::default(),
        )
        .unwrap();
        let error = process.verify_version("9.9.9").unwrap_err().to_string();
        assert!(error.contains("9.9.9"), "{error}");
        assert!(error.contains("0.146.0"), "{error}");
        process.shutdown();
    }

    #[test]
    fn latest_version_contract_accepts_any_reported_version() {
        let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
            return;
        };
        let mut process = CodexProcess::spawn(
            Path::new(&binary),
            std::env::temp_dir().to_str().unwrap_or("/tmp"),
            &[],
            &[],
            ShutdownSignal::default(),
        )
        .unwrap();
        process.verify_version("latest").unwrap();
        process.shutdown();
    }

    #[test]
    fn missing_binary_is_reported_before_spawn() {
        let result = CodexProcess::spawn(
            Path::new("/definitely/missing/codex"),
            "/tmp",
            &[],
            &[],
            ShutdownSignal::default(),
        );
        assert!(result.is_err());
        assert!(result.err().unwrap().to_string().contains("missing"));
    }
}
