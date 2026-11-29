use acp_core::{ClientEvent, CodexAppServerSessionConfig, SessionConfig, SessionHandle};
use codex_app_server_bridge::CodexAppServerBridge;
use std::sync::Arc;
use std::time::{Duration, Instant};
use workspace_model::SessionConfigCategory;

#[test]
fn encoded_byok_model_switch_keeps_runtime_provider_and_uses_settings_update() {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        eprintln!("skipping byok switch test: KODEX_MOCK_CODEX_BINARY is not set");
        return;
    };
    let scenario = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/mock-codex-app-server/fixtures/scenarios/bridge-byok-switch.json"
    );
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    acp_core::set_codex_session_backend(Arc::new(CodexAppServerBridge::new()));
    let mut handle = SessionHandle::start(SessionConfig {
        workspace_root: workspace.display().to_string(),
        app_data_root: root.path().display().to_string(),
        model: "gpt-5.1-codex".into(),
        agent_command: "codex".into(),
        agent_env: vec![(
            "KODEX_MODEL_PROVIDER_MAP".into(),
            r#"[{"model":"kodex-provider/byok/deepseek/deepseek-chat","display_name":"DeepSeek Chat","provider":"byok","provider_label":"BYOK"}]"#.into(),
        )],
        resume_session_id: None,
        log_id: "bridge-byok".into(),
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
    wait_started(&mut handle);

    let events = handle
        .set_model("kodex-provider/byok/deepseek/deepseek-chat", None)
        .unwrap();
    let state = events
        .iter()
        .find_map(|event| match event {
            ClientEvent::SessionConfigUpdated { state } => Some(state),
            _ => None,
        })
        .expect("config state");
    let model = state
        .controls
        .iter()
        .find(|control| control.category == SessionConfigCategory::Model)
        .expect("model control");
    assert_eq!(model.current_value_id, "deepseek-chat");
    assert!(model.choices.iter().any(|choice| {
        choice.id == "kodex-provider/byok/deepseek/deepseek-chat"
            && choice.provider.as_deref() == Some("byok")
            && choice.label == "DeepSeek Chat"
    }));
    handle.shutdown();
}

fn wait_started(handle: &mut SessionHandle) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if handle
            .collect_pending_events()
            .iter()
            .any(|event| matches!(event, ClientEvent::SessionStarted { .. }))
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out waiting for scripted app-server startup");
}
