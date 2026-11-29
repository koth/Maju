use acp_core::{ClientEvent, CodexAppServerSessionConfig, SessionConfig, SessionHandle};
use codex_app_server_bridge::CodexAppServerBridge;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[test]
fn thread_start_receives_kodex_thread_config() {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        return;
    };
    let scenario = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/mock-codex-app-server/fixtures/scenarios/bridge-thread-config.json"
    );
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let thread_config = serde_json::json!({
        "base_instructions": "base instructions",
        "developer_instructions": "developer instructions",
        "config": {
            "experimental_request_user_input": {"enabled": true},
            "memories": {"generate_memories": false, "use_memories": false}
        }
    })
    .to_string();

    acp_core::set_codex_session_backend(Arc::new(CodexAppServerBridge::new()));
    let mut handle = SessionHandle::start(SessionConfig {
        workspace_root: workspace.display().to_string(),
        app_data_root: root.path().display().to_string(),
        model: "gpt-5.1-codex".into(),
        agent_command: "codex".into(),
        agent_env: vec![("KODEX_CODEX_THREAD_CONFIG".into(), thread_config)],
        resume_session_id: None,
        log_id: "bridge-thread-config".into(),
        acp_port: 0,
        remote_ssh: None,
        mcp_servers: Vec::new(),
        harness_endpoint: None,
        agent_preset: None,
        codex_app_server: Some(CodexAppServerSessionConfig {
            binary_path: binary.to_string_lossy().into_owned(),
            expected_version: "0.146.0".into(),
            expected_revision: codex_app_server_bridge::CODEX_APP_SERVER_REVISION.into(),
            replay_history: false,
            extra_args: vec!["--scenario".into(), scenario.into()],
        }),
    })
    .unwrap();

    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if handle
            .collect_pending_events()
            .iter()
            .any(|event| matches!(event, ClientEvent::SessionStarted { session_id } if session_id == "thr_config"))
        {
            handle.shutdown();
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!(
        "thread start did not receive thread config; last_error={:?}",
        handle.last_error()
    );
}
