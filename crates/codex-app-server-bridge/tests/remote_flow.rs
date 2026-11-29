use acp_core::{
    ClientEvent, CodexAppServerSessionConfig, RemoteSshSessionConfig, SessionConfig, SessionHandle,
};
use codex_app_server_bridge::CodexAppServerBridge;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[test]
fn remote_ssh_stdio_prompt_streams_and_shuts_down_without_orphan() {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        eprintln!("skipping remote test: KODEX_MOCK_CODEX_BINARY is not set");
        return;
    };
    let scenario = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/mock-codex-app-server/fixtures/scenarios/bridge-basic-turn.json"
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
        log_id: "bridge-remote".into(),
        acp_port: 0,
        remote_ssh: Some(RemoteSshSessionConfig {
            ssh_target: "fake@remote".into(),
            ssh_port: None,
            remote_workspace_root: workspace.display().to_string(),
            local_port: 0,
            remote_port: 0,
            reverse_forwards: Vec::new(),
            ssh_command: Some(binary.to_string_lossy().into_owned()),
            ssh_password: None,
        }),
        mcp_servers: Vec::new(),
        harness_endpoint: None,
        agent_preset: None,
        codex_app_server: Some(CodexAppServerSessionConfig {
            binary_path: "'/remote/bin/codex'".into(),
            expected_version: "0.146.0".into(),
            expected_revision: codex_app_server_bridge::CODEX_APP_SERVER_REVISION.into(),
            replay_history: false,
            extra_args: vec!["--scenario".into(), scenario.into()],
        }),
    })
    .unwrap();
    wait_started(&mut handle);
    let events = handle.send_prompt("Say hello").unwrap();
    let assistant = events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::MessageChunk { role, content }
                if *role == workspace_model::MessageRole::Assistant =>
            {
                Some(content.as_str())
            }
            _ => None,
        })
        .collect::<String>();
    assert_eq!(assistant, "Hello, world.");
    handle.shutdown();
    assert!(!handle.is_alive());
}

#[test]
fn remote_steer_and_cancel_settle_once() {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        return;
    };
    let scenario = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/mock-codex-app-server/fixtures/scenarios/bridge-steer-cancel.json"
    );
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("workspace")).unwrap();
    acp_core::set_codex_session_backend(Arc::new(CodexAppServerBridge::new()));
    let mut handle = start_remote(binary.to_string_lossy().into_owned(), scenario, root.path());
    wait_started(&mut handle);
    let mut task = handle.send_prompt_async("Start").unwrap();
    handle
        .send_steer_content(vec![workspace_model::UserPromptContent::text("More")])
        .unwrap();
    handle.cancel_prompt().unwrap();
    let mut events = Vec::new();
    while !task.is_finished() {
        events.extend(task.wait_for_events(&mut handle).unwrap());
    }
    events.extend(task.into_events());
    assert_eq!(
        events
            .iter()
            .filter_map(|event| match event {
                ClientEvent::MessageChunk { content, .. } => Some(content.as_str()),
                _ => None,
            })
            .collect::<String>(),
        "AB"
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, ClientEvent::TurnFinished { .. }))
            .count(),
        1
    );
    handle.shutdown();
}

#[test]
fn remote_fork_and_legacy_resume_use_the_remote_thread() {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        return;
    };
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("workspace")).unwrap();
    acp_core::set_codex_session_backend(Arc::new(CodexAppServerBridge::new()));
    let binary = binary.to_string_lossy().into_owned();
    let fork_scenario = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/mock-codex-app-server/fixtures/scenarios/bridge-fork.json"
    );
    let mut fork_handle = start_remote(binary.clone(), fork_scenario, root.path());
    wait_started(&mut fork_handle);
    assert_eq!(
        fork_handle
            .fork_session(99, Some("fix parser".into()), 2)
            .unwrap(),
        "thr_child"
    );
    fork_handle.shutdown();

    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("workspace")).unwrap();
    let resume_scenario = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/mock-codex-app-server/fixtures/scenarios/bridge-resume.json"
    );
    let mut resumed = start_remote_with(
        binary,
        resume_scenario,
        root.path(),
        Some("thr_existing"),
        Vec::new(),
        Vec::new(),
    );
    let started = wait_started_events(&mut resumed);
    assert!(started.iter().any(
        |event| matches!(event, ClientEvent::SessionStarted { session_id } if session_id == "thr_existing")
    ));
    assert!(
        !started
            .iter()
            .any(|event| matches!(event, ClientEvent::MessageChunk { .. }))
    );
    resumed.shutdown();
}

#[test]
fn remote_byok_model_switch_keeps_runtime_provider() {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        return;
    };
    let scenario = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/mock-codex-app-server/fixtures/scenarios/bridge-byok-switch.json"
    );
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("workspace")).unwrap();
    acp_core::set_codex_session_backend(Arc::new(CodexAppServerBridge::new()));
    let mut handle = start_remote_with(
        binary.to_string_lossy().into_owned(),
        scenario,
        root.path(),
        None,
        vec![(
            "KODEX_MODEL_PROVIDER_MAP".into(),
            r#"[{"model":"kodex-provider/byok/deepseek/deepseek-chat","display_name":"DeepSeek Chat","provider":"byok","provider_label":"BYOK"}]"#.into(),
        )],
        Vec::new(),
    );
    wait_started(&mut handle);
    let events = handle
        .set_model("kodex-provider/byok/deepseek/deepseek-chat", None)
        .unwrap();
    assert!(events.iter().any(|event| matches!(
        event,
        ClientEvent::SessionConfigUpdated { state }
            if state.controls.iter().any(|control| control.id == "model"
                && control.choices.iter().any(|choice| choice.provider.as_deref() == Some("byok")))
    )));
    handle.shutdown();
}

#[test]
fn remote_pending_approval_shutdown_reaps_the_ssh_child() {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        return;
    };
    let scenario = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/mock-codex-app-server/fixtures/scenarios/bridge-command-approval.json"
    );
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("workspace")).unwrap();
    acp_core::set_codex_session_backend(Arc::new(CodexAppServerBridge::new()));
    let mut handle = start_remote(binary.to_string_lossy().into_owned(), scenario, root.path());
    wait_started(&mut handle);
    let _task = handle.send_prompt_async("Run a command").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut pending = false;
    while Instant::now() < deadline && !pending {
        pending = handle
            .collect_pending_events()
            .iter()
            .any(|event| matches!(event, ClientEvent::ToolPermissionRequest { .. }));
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(pending, "remote approval was never surfaced");
    handle.shutdown();
    assert!(!handle.is_alive());
}

#[test]
fn remote_file_change_approval_round_trips_write_gate() {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        return;
    };
    let scenario = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/mock-codex-app-server/fixtures/scenarios/bridge-file-approval.json"
    );
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("workspace")).unwrap();
    acp_core::set_codex_session_backend(Arc::new(CodexAppServerBridge::new()));
    let mut handle = start_remote(binary.to_string_lossy().into_owned(), scenario, root.path());
    wait_started(&mut handle);
    let mut task = handle.send_prompt_async("Edit a file").unwrap();
    let mut resolved = false;
    let mut events = Vec::new();
    while !task.is_finished() {
        for event in task.wait_for_events(&mut handle).unwrap() {
            if let ClientEvent::ToolPermissionRequest { id, name, .. } = &event {
                assert_eq!(id, "patch-1");
                assert_eq!(name, "apply_patch");
                assert!(
                    handle
                        .resolve_permission(id, Some("accept".into()), None, None)
                        .unwrap()
                );
                resolved = true;
            }
            events.push(event);
        }
    }
    events.extend(task.into_events());
    assert!(resolved);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ClientEvent::TurnFinished { .. }))
    );
    handle.shutdown();
}

#[test]
fn remote_wedged_initialize_shutdown_reaps_the_ssh_child() {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        return;
    };
    let scenario = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/mock-codex-app-server/fixtures/scenarios/bridge-wedged.json"
    );
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("workspace")).unwrap();
    acp_core::set_codex_session_backend(Arc::new(CodexAppServerBridge::new()));
    let mut handle = start_remote(binary.to_string_lossy().into_owned(), scenario, root.path());
    handle.shutdown();
    assert!(!handle.is_alive());
}

#[test]
fn remote_thread_config_and_usage_cross_stdio() {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        return;
    };
    let scenario = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/mock-codex-app-server/fixtures/scenarios/bridge-remote-config.json"
    );
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("workspace")).unwrap();
    acp_core::set_codex_session_backend(Arc::new(CodexAppServerBridge::new()));
    let mut handle = start_remote_with(
        binary.to_string_lossy().into_owned(),
        scenario,
        root.path(),
        None,
        Vec::new(),
        vec![acp_core::http_mcp_server(
            "kodex-web-tools",
            "http://127.0.0.1:3456/mcp",
            Vec::<(&str, &str)>::new(),
        )],
    );
    let mut events = wait_started_events(&mut handle);
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline
        && !events
            .iter()
            .any(|event| matches!(event, ClientEvent::UsageUpdated { .. }))
    {
        events.extend(handle.collect_pending_events());
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(events.iter().any(|event| matches!(
        event,
        ClientEvent::UsageUpdated { usage }
            if usage.scope == workspace_model::UsageEventScope::ContextSnapshot
                && usage.context.window_tokens == Some(4096)
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        ClientEvent::UsageUpdated { usage }
            if usage.scope == workspace_model::UsageEventScope::SessionTotal
                && usage.tokens.total_tokens == Some(30)
    )));

    handle.shutdown();
}

fn start_remote(binary: String, scenario: &str, root: &std::path::Path) -> SessionHandle {
    start_remote_with(binary, scenario, root, None, Vec::new(), Vec::new())
}

fn start_remote_with(
    binary: String,
    scenario: &str,
    root: &std::path::Path,
    resume_session_id: Option<&str>,
    agent_env: Vec<(String, String)>,
    mcp_servers: Vec<acp_core::McpServerSpec>,
) -> SessionHandle {
    SessionHandle::start(SessionConfig {
        workspace_root: root.join("workspace").display().to_string(),
        app_data_root: root.display().to_string(),
        model: "gpt-5.1-codex".into(),
        agent_command: "codex".into(),
        agent_env,
        resume_session_id: resume_session_id.map(str::to_string),
        log_id: "bridge-remote".into(),
        acp_port: 0,
        remote_ssh: Some(RemoteSshSessionConfig {
            ssh_target: "fake@remote".into(),
            ssh_port: None,
            remote_workspace_root: root.join("workspace").display().to_string(),
            local_port: 0,
            remote_port: 0,
            reverse_forwards: Vec::new(),
            ssh_command: Some(binary),
            ssh_password: None,
        }),
        mcp_servers,
        harness_endpoint: None,
        agent_preset: None,
        codex_app_server: Some(CodexAppServerSessionConfig {
            binary_path: "'/remote/bin/codex'".into(),
            expected_version: "0.146.0".into(),
            expected_revision: codex_app_server_bridge::CODEX_APP_SERVER_REVISION.into(),
            replay_history: false,
            extra_args: vec!["--scenario".into(), scenario.into()],
        }),
    })
    .unwrap()
}

fn wait_started_events(handle: &mut SessionHandle) -> Vec<ClientEvent> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut events = Vec::new();
    while Instant::now() < deadline {
        events.extend(handle.collect_pending_events());
        if events
            .iter()
            .any(|event| matches!(event, ClientEvent::SessionStarted { .. }))
        {
            return events;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out waiting for scripted remote app-server startup");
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
    panic!(
        "timed out waiting for scripted remote app-server startup; last_error={:?}",
        handle.last_error()
    );
}
