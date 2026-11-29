use acp_core::{ClientEvent, CodexAppServerSessionConfig, SessionConfig, SessionHandle};
use codex_app_server_bridge::CodexAppServerBridge;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[test]
fn pinned_binary_initializes_and_starts_an_isolated_thread() {
    let Some(binary) = std::env::var_os("KODEX_CODEX_BINARY") else {
        eprintln!("skipping live Codex startup test: KODEX_CODEX_BINARY is not set");
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("workspace");
    let codex_home = root.path().join("codex-home");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::create_dir_all(&codex_home).unwrap();

    acp_core::set_codex_session_backend(Arc::new(CodexAppServerBridge::new()));
    let mut handle = SessionHandle::start(SessionConfig {
        workspace_root: workspace.display().to_string(),
        app_data_root: root.path().display().to_string(),
        model: "Agent default".into(),
        agent_command: "codex".into(),
        agent_env: vec![("CODEX_HOME".into(), codex_home.display().to_string())],
        resume_session_id: None,
        log_id: "live-codex-startup".into(),
        acp_port: 0,
        remote_ssh: None,
        mcp_servers: Vec::new(),
        harness_endpoint: None,
        agent_preset: None,
        codex_app_server: Some(CodexAppServerSessionConfig {
            binary_path: binary.to_string_lossy().into_owned(),
            expected_version: "latest".into(),
            expected_revision: codex_app_server_bridge::CODEX_APP_SERVER_REVISION.into(),
            replay_history: false,
            extra_args: Vec::new(),
        }),
    })
    .unwrap();

    let deadline = Instant::now() + Duration::from_secs(60);
    let mut session_id = None;
    while Instant::now() < deadline {
        for event in handle.collect_pending_events() {
            match event {
                ClientEvent::SessionStarted { session_id: id } => {
                    session_id = Some(id);
                }
                ClientEvent::Interrupted { reason } => {
                    panic!("Codex app-server interrupted before SessionStarted: {reason}");
                }
                _ => {}
            }
        }
        if session_id.is_some() {
            break;
        }
        if !handle.is_alive() {
            panic!(
                "Codex app-server worker exited before SessionStarted: {:?}",
                handle.last_error()
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let session_id = session_id.expect("timed out waiting for Codex SessionStarted");
    assert!(!session_id.is_empty());
    handle.shutdown();
}
