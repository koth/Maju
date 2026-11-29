//! Direct Codex app-server backend for Kodex.
//!
//! The crate depends on Codex's protocol types only. Codex Core runs in the
//! separately managed `codex app-server --stdio` child process, never in the
//! Kodex desktop process. Raw protocol values stay at this edge and are mapped
//! to `acp_core::ClientEvent` before reaching app-core or the UI.

pub mod mapping;
pub mod process;
pub mod prompt;
pub mod redaction;
pub mod rpc;
pub mod session;

use acp_core::runtime::CodexSessionBackend;
use acp_core::{ClientEvent, PermissionBroker, RuntimeCommand, SessionConfig, ShutdownSignal};

pub const CODEX_APP_SERVER_VERSION: &str = "0.146.0";
pub const CODEX_APP_SERVER_REVISION: &str = "e363b08c9175ac1cbe5893615dd2cb9ddf95043b";

#[derive(Debug, Default)]
pub struct CodexAppServerBridge;

impl CodexAppServerBridge {
    pub fn new() -> Self {
        Self
    }
}

impl CodexSessionBackend for CodexAppServerBridge {
    fn run_session(
        &self,
        config: SessionConfig,
        tx_events: std::sync::mpsc::Sender<ClientEvent>,
        rx_commands: std::sync::mpsc::Receiver<RuntimeCommand>,
        permission_broker: PermissionBroker,
        shutdown_signal: ShutdownSignal,
    ) -> anyhow::Result<()> {
        session::run_codex_session(
            config,
            tx_events,
            rx_commands,
            permission_broker,
            shutdown_signal,
        )
    }
}
