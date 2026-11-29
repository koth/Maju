use acp_core::{ClientEvent, CodexAppServerSessionConfig, SessionConfig, SessionHandle};
use codex_app_server_bridge::CodexAppServerBridge;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use workspace_model::PermissionInputResponse;

#[test]
fn user_input_questions_return_official_answer_shape() {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        eprintln!("skipping user input test: KODEX_MOCK_CODEX_BINARY is not set");
        return;
    };
    let scenario = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/mock-codex-app-server/fixtures/scenarios/bridge-user-input.json"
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
        agent_env: Vec::new(),
        resume_session_id: None,
        log_id: "bridge-user-input".into(),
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

    let mut task = handle.send_prompt_async("Ask me").unwrap();
    let mut saw_question = false;
    let mut events = Vec::new();
    while !task.is_finished() {
        for event in task.wait_for_events(&mut handle).unwrap() {
            if let ClientEvent::ToolPermissionRequest {
                id,
                input: Some(input),
                ..
            } = &event
            {
                assert_eq!(id, "question-1");
                assert_eq!(input.questions.len(), 1);
                assert_eq!(input.questions[0].id, "scope");
                assert_eq!(input.questions[0].options.len(), 2);
                saw_question = true;
                let mut answers = BTreeMap::new();
                answers.insert("scope".into(), vec!["Frontend".into()]);
                assert!(
                    handle
                        .resolve_permission(
                            id,
                            None,
                            None,
                            Some(PermissionInputResponse { answers }),
                        )
                        .unwrap()
                );
            }
            events.push(event);
        }
    }
    events.extend(task.into_events());
    assert!(saw_question);
    assert!(events.iter().any(|event| matches!(
        event,
        ClientEvent::ToolPermissionResolved { id, outcome }
            if id == "question-1" && outcome == "answered"
    )));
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
