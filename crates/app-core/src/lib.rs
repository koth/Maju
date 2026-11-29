mod application;
mod attachment_cache;
pub mod automation;
mod bootstrap;
pub mod browser_cleanup;
pub mod browser_docs;
pub mod browser_injection;
pub mod browser_install;
pub mod browser_mcp;
pub mod browser_preflight;
pub mod browser_server;
pub mod capability_state;
pub mod dsh_bringup;
mod editor_files;
mod file_tracker;
mod handoff;
mod image_api;
mod image_capability;
mod image_mcp;
pub mod mcp_version;
pub mod panel_browser;
pub mod panel_browser_tools;
mod paths;
mod reducer;
pub mod remote_bootstrap;
mod remote_control;
pub mod remote_profiles;
pub mod remote_ssh;
mod remote_workspace;
pub mod screenshot_pipeline;
pub mod settings;
pub mod shared_mcp;
pub mod skillhub;
pub mod skills;
pub mod startup_perf;
pub mod web_tools;
pub mod web_tools_mcp;
mod workspace_files;

pub use application::{
    AppUpdate, Application, HistoryPage, UiPatchCursor, UiSnapshotUpdate,
    normalize_path_for_storage, normalize_tracked_path, project_remote_patch,
    project_remote_snapshot,
};
pub use dsh_bringup::{dsh_bringup, init_dsh_bringup};
pub use paths::AppPaths;

/// Register the direct Codex app-server backend without introducing a desktop
/// dependency on the bridge crate. Registration is idempotent at acp-core.
pub fn init_codex_app_server_backend() {
    acp_core::set_codex_session_backend(std::sync::Arc::new(
        codex_app_server_bridge::CodexAppServerBridge::new(),
    ));
}
pub use remote_control::{AppCoreRemoteControl, RemoteControl, RemoteGetState};

pub fn list_remote_workspace_dir(
    config: &acp_core::RemoteSshSessionConfig,
    path: &str,
) -> Result<Vec<workspace_model::FileEntry>, String> {
    remote_workspace::RemoteWorkspaceClient::new(config)
        .list_dir(path)
        .map_err(|error| format!("failed to list remote directory: {error}"))
}

pub fn read_remote_workspace_file(
    config: &acp_core::RemoteSshSessionConfig,
    path: &str,
) -> Result<workspace_model::EditorFileSnapshot, String> {
    remote_workspace::RemoteWorkspaceClient::new(config)
        .read_file(path)
        .map_err(|error| format!("failed to load remote file: {error}"))
}

pub fn refresh_remote_git_status(
    config: &acp_core::RemoteSshSessionConfig,
) -> Result<workspace_model::RepositorySnapshot, String> {
    remote_workspace::RemoteWorkspaceClient::new(config)
        .git_status()
        .map_err(|error| format!("failed to refresh remote git status: {error}"))
}

pub fn build_dormant_remote_workspace_ui(
    remote: workspace_model::RemoteLinuxWorkspace,
) -> Result<workspace_model::UiSnapshot, String> {
    let mut ui = bootstrap::build_initial_remote_ui(remote)
        .map_err(|error| format!("failed to build dormant remote workspace: {error}"))?;
    ui.workspace_connected = false;
    ui.repository.branch = "未连接".into();
    ui.repository.head = "双击项目目录后连接".into();
    ui.session.title = "远程工作区未连接".into();
    let created_at = ui
        .messages
        .first()
        .map(|message| message.created_at.clone())
        .unwrap_or_default();
    let notice = workspace_model::ChatMessage {
        id: uuid::Uuid::new_v4(),
        role: workspace_model::MessageRole::Assistant,
        body: format!(
            "{} 尚未连接。双击左侧项目目录后，将重新连接远程机器并启动远程 ACP。",
            ui.workspace.name
        ),
        created_at,
        ..Default::default()
    };
    let notice_id = notice.id;
    ui.timeline
        .insert(0, workspace_model::TimelineItem::Message(notice_id));
    ui.messages.insert(0, notice);
    ui.tools.clear();
    ui.timeline.retain(|item| match item {
        workspace_model::TimelineItem::Tool(_) => false,
        workspace_model::TimelineItem::Message(_) => true,
        workspace_model::TimelineItem::Thinking(_) => true,
    });
    Ok(ui)
}

#[cfg(test)]
mod tests {
    use super::{AppPaths, Application, UiPatchCursor, UiSnapshotUpdate};
    use acp_core::ClientEvent;
    use session_store::SessionStore;
    use workspace_model::{
        AgentPlanEntry, AgentPlanEntryPriority, AgentPlanEntryStatus, DiffHunk, DiffLine,
        DiffLineKind, FileChangeType, MessageRole, SessionConfigCategory, SessionConfigChoice,
        SessionConfigControl, SessionConfigSource, SessionConfigState, SessionFileChange,
        TerminalOutput, ThinkingStatus, TimelineItem, ToolStatus, UserPromptContent,
    };

    use tempfile::tempdir;

    #[test]
    fn remote_projection_keeps_the_delta_chain_aligned_with_the_projected_body() {
        // Regression: the phone seeds its append-only stream store from the
        // (projected) snapshot body and then validates every `message_deltas`
        // append against `base_len` — the length of the UNPROJECTED body. While
        // the projection capped bodies at 2K, any snapshot for a longer message
        // made the very next delta mismatch, so the phone resynced in a loop
        // and never rendered the rest of the answer.
        let dir = tempdir().unwrap();
        let mut app = test_app(&dir);
        let mut cursor = UiPatchCursor::default();
        // Skip the seeded conversation: start from a cursor on the real state.
        let _ = app.lightweight_ui_update(&mut cursor);

        let long_prefix = "答".repeat(3000);
        app.ui.messages.push(workspace_model::ChatMessage {
            id: uuid::Uuid::new_v4(),
            role: MessageRole::Assistant,
            body: long_prefix.clone(),
            created_at: String::new(),
            is_steer: false,
        });
        app.ui.revision += 1;

        let update = app
            .lightweight_ui_update(&mut cursor)
            .expect("the new message should produce an update");
        let patch = match update {
            UiSnapshotUpdate::Patch(patch) => match patch.messages.first() {
                Some(message) => message.clone(),
                None => panic!("the first sighting of a message travels in `messages`"),
            },
            UiSnapshotUpdate::Full(snapshot) => snapshot
                .messages
                .last()
                .expect("full snapshot carries the message")
                .clone(),
        };
        let projected = app_core_remote_projection(patch);

        // The phone's local body and the backend's base_len must agree: the
        // projection must not have shortened the body the delta extends.
        assert_eq!(
            projected.body, long_prefix,
            "the projected body must stay intact for the delta chain"
        );

        app.ui
            .messages
            .last_mut()
            .unwrap()
            .body
            .push_str(" 追加的结尾");
        app.ui.revision += 1;

        let next = app
            .lightweight_ui_update(&mut cursor)
            .expect("appending to the body should produce a delta patch");
        let delta_patch = match next {
            UiSnapshotUpdate::Patch(patch) => patch,
            UiSnapshotUpdate::Full(_) => panic!("append should stay incremental"),
        };
        let delta = delta_patch
            .message_deltas
            .first()
            .expect("append produces one delta");
        assert_eq!(delta.append, " 追加的结尾");
        assert_eq!(
            delta.base_len,
            long_prefix.encode_utf16().count() as u64,
            "base_len is the unprojected base body length"
        );
    }

    /// Project a single message body the way the relay path does, to assert the
    /// phone-side seeding invariant.
    fn app_core_remote_projection(
        message: workspace_model::ChatMessage,
    ) -> workspace_model::ChatMessage {
        let dir = tempdir().unwrap();
        let app = test_app(&dir);
        let mut snapshot = app.lightweight_ui_snapshot();
        snapshot.messages = vec![message];
        snapshot.timeline = vec![TimelineItem::Message(snapshot.messages[0].id)];
        super::project_remote_snapshot(snapshot)
            .messages
            .into_iter()
            .next()
            .expect("the projection keeps the referenced message")
    }

    #[test]
    fn send_prompt_adds_messages_and_tool_updates() {
        let dir = tempdir().unwrap();
        let mut app = test_app(&dir);
        let starting_messages = app.ui.messages.len();
        app.send_prompt("Review current changes").unwrap();
        assert!(app.ui.messages.len() > starting_messages);
        assert!(app.ui.messages.iter().any(|message| message.role
            == workspace_model::MessageRole::Assistant
            && message.body.contains("Real ACP session connected")));
        assert!(
            app.ui
                .tools
                .iter()
                .any(|tool| tool.status == ToolStatus::Succeeded)
        );
        assert!(app.ui.agent_plan.is_empty());
    }

    #[test]
    fn background_prompt_polling_does_not_block_when_no_events_are_ready() {
        let dir = tempdir().unwrap();
        let mut app = test_app(&dir);

        app.send_prompt_background("first turn").unwrap();
        while app.has_in_flight_prompt() {
            app.poll_prompt_progress();
        }

        app.send_prompt_background("second turn").unwrap();
        std::thread::scope(|scope| {
            let poll = scope.spawn(|| app.poll_prompt_progress());
            std::thread::sleep(std::time::Duration::from_millis(10));
            assert!(
                poll.is_finished(),
                "poll_prompt_progress should not block the UI thread"
            );
            poll.join().unwrap();
        });
    }

    #[test]
    fn send_prompt_background_clears_current_turn_usage_before_first_token_count() {
        // P3: a new turn must reset the "本轮" dock figure so stale usage from
        // the previous turn does not leak into the dock before the first
        // TokenCount of the new turn arrives.
        let dir = tempdir().unwrap();
        let mut app = test_app(&dir);

        // Seed a previous turn's token breakdown.
        app.ui.usage.current_turn = workspace_model::UsageTokenBreakdown {
            input_tokens: Some(100),
            output_tokens: Some(30),
            total_tokens: Some(180),
            ..Default::default()
        };
        assert_eq!(app.ui.usage.current_turn.total_tokens, Some(180));

        // Starting a new background prompt must clear current_turn synchronously,
        // before any TokenCount from the agent arrives.
        app.send_prompt_background("next turn").unwrap();
        assert!(app.ui.usage.current_turn.total_tokens.is_none());
        assert!(app.ui.usage.current_turn.input_tokens.is_none());
        assert!(app.ui.usage.current_turn.output_tokens.is_none());

        // Drain the in-flight prompt so the test does not leave a dangling task.
        while app.has_in_flight_prompt() {
            app.poll_prompt_progress();
        }
    }

    #[test]
    fn lightweight_ui_update_emits_full_then_incremental_patches() {
        let dir = tempdir().unwrap();
        let mut app = test_app(&dir);
        let mut cursor = UiPatchCursor::default();

        let initial = app
            .lightweight_ui_update(&mut cursor)
            .expect("first update should seed the patch cursor with a full snapshot");
        let initial_timeline_len = match initial {
            UiSnapshotUpdate::Full(snapshot) => snapshot.timeline.len(),
            UiSnapshotUpdate::Patch(_) => panic!("first update must be full"),
        };
        assert!(app.lightweight_ui_update(&mut cursor).is_none());

        app.send_prompt_background("hello from patch cursor")
            .unwrap();

        let next = app
            .lightweight_ui_update(&mut cursor)
            .expect("new user prompt should produce a patch");
        let patch = match next {
            UiSnapshotUpdate::Patch(patch) => patch,
            UiSnapshotUpdate::Full(_) => panic!("same session should not re-emit full snapshots"),
        };

        assert_eq!(patch.timeline_start, initial_timeline_len);
        assert_eq!(patch.timeline.len(), 1);
        assert_eq!(patch.messages.len(), 1);
        assert!(patch.message_deltas.is_empty());
        assert_eq!(patch.messages[0].role, MessageRole::User);
        assert!(patch.messages[0].body.contains("hello from patch cursor"));
        assert!(patch.repository.is_none());
        assert!(app.lightweight_ui_update(&mut cursor).is_none());

        app.ui
            .messages
            .last_mut()
            .expect("prompt should create a message")
            .body
            .push_str(" with appended text");
        app.ui.revision += 1;

        let append_update = app
            .lightweight_ui_update(&mut cursor)
            .expect("appended body should produce a delta patch");
        let append_patch = match append_update {
            UiSnapshotUpdate::Patch(patch) => patch,
            UiSnapshotUpdate::Full(_) => panic!("append should stay incremental"),
        };
        assert!(append_patch.messages.is_empty());
        assert_eq!(append_patch.message_deltas.len(), 1);
        assert_eq!(append_patch.message_deltas[0].append, " with appended text");
        // base_len is the UTF-16 length of the base body the delta extends —
        // the frontend compares it against the JS `.length` of its local
        // stream-store body to detect a desynced append-only store.
        assert_eq!(
            append_patch.message_deltas[0].base_len,
            "hello from patch cursor".encode_utf16().count() as u64
        );
        assert!(append_patch.repository.is_none());

        app.ui
            .messages
            .last_mut()
            .expect("prompt should create a message")
            .body
            .push_str("🦀");
        app.ui.revision += 1;

        let emoji_update = app
            .lightweight_ui_update(&mut cursor)
            .expect("appended body should produce a delta patch");
        let emoji_patch = match emoji_update {
            UiSnapshotUpdate::Patch(patch) => patch,
            UiSnapshotUpdate::Full(_) => panic!("append should stay incremental"),
        };
        assert_eq!(emoji_patch.message_deltas[0].append, "🦀");
        // A non-BMP char is one Rust char but two UTF-16 code units: base_len
        // must count UTF-16 units, not chars or bytes.
        assert_eq!(
            emoji_patch.message_deltas[0].base_len,
            "hello from patch cursor with appended text"
                .encode_utf16()
                .count() as u64
        );

        app.ui.repository.branch = "feature/snapshot-patch".into();
        app.ui.revision += 1;

        let repository_update = app
            .lightweight_ui_update(&mut cursor)
            .expect("repository changes should produce a patch");
        let repository_patch = match repository_update {
            UiSnapshotUpdate::Patch(patch) => patch,
            UiSnapshotUpdate::Full(_) => {
                panic!("repository updates should stay incremental for the same session")
            }
        };
        assert_eq!(
            repository_patch
                .repository
                .as_ref()
                .map(|repo| repo.branch.as_str()),
            Some("feature/snapshot-patch"),
        );
    }

    #[test]
    fn background_prompt_can_send_image_content() {
        let dir = tempdir().unwrap();
        let mut app = test_app(&dir);
        wait_for_image_prompt_capability(&mut app);

        app.send_prompt_content_background(vec![
            UserPromptContent::text("Describe this image"),
            UserPromptContent::image_with_thumbnail(
                "aW1hZ2U=",
                "image/png",
                Some("sample.png".into()),
                "dGh1bWI=",
                "image/png",
            ),
            UserPromptContent::file("ZmlsZQ==", Some("text/plain".into()), "notes.txt"),
        ])
        .unwrap();
        while app.has_in_flight_prompt() {
            app.poll_prompt_progress();
        }

        assert!(app.ui.messages.iter().any(|message| {
            message.body.contains("Describe this image")
                && message
                    .body
                    .contains("![Image: sample.png](data:image/png;base64,dGh1bWI= \"file://")
                && message.body.contains("[File: notes.txt]")
        }));
        assert!(
            dir.path()
                .join("home")
                .join(".kodex")
                .join("attachments")
                .read_dir()
                .unwrap()
                .next()
                .is_some(),
            "sent image originals should be cached for timeline previews"
        );
        assert!(app.ui.messages.iter().any(|message| message.role
            == workspace_model::MessageRole::Assistant
            && message.body.contains("Real ACP session connected")));
    }

    #[test]
    #[ignore = "mock-agent startup handshake timing is flaky under parallel test runs"]
    fn idle_startup_loads_agent_available_commands() {
        let dir = tempdir().unwrap();
        let mut app = test_app(&dir);

        wait_for_available_commands(&mut app);

        assert!(
            app.ui
                .available_commands
                .iter()
                .any(|command| command.name == "mock"),
            "startup slash commands should be visible before the first prompt"
        );
    }

    #[test]
    #[ignore = "mock-agent startup handshake timing is flaky under parallel test runs"]
    fn background_prompt_displays_workspace_mentions_before_text() {
        let dir = tempdir().unwrap();
        let referenced_dir = dir.path().join("packages/backend");
        std::fs::create_dir_all(&referenced_dir).unwrap();
        std::fs::write(
            referenced_dir.join(".env"),
            (1..=24)
                .map(|line| format!("KEY_{line}=value"))
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
        let mut app = test_app(&dir);
        wait_for_image_prompt_capability(&mut app);

        app.send_prompt_content_background(vec![
            UserPromptContent::workspace_file("packages/backend/.env", Some(21), Some(21)),
            UserPromptContent::text("打标签用的key，默认是这里的吗"),
        ])
        .unwrap();

        let user_message = app
            .ui
            .messages
            .iter()
            .rev()
            .find(|message| message.role == workspace_model::MessageRole::User)
            .unwrap();
        assert_eq!(
            user_message.body,
            "@packages/backend/.env#L21\n\n打标签用的key，默认是这里的吗"
        );

        while app.has_in_flight_prompt() {
            app.poll_prompt_progress();
        }
    }

    #[test]
    fn new_background_prompt_clears_previous_plan() {
        let dir = tempdir().unwrap();
        let mut app = test_app(&dir);
        app.ui.agent_plan = vec![plan_entry(
            "Old plan",
            AgentPlanEntryPriority::High,
            AgentPlanEntryStatus::Pending,
        )];

        app.send_prompt_background("new work").unwrap();

        assert!(app.ui.agent_plan.is_empty());
    }

    #[test]
    fn reducer_syncs_session_config_into_summary_metadata() {
        let dir = tempdir().unwrap();
        let mut ui = super::bootstrap::build_initial_ui(dir.path()).unwrap();

        // Mode controls only sync into the session summary when they are
        // LocalMode (the local permission broker). LegacyMode controls carry
        // agent-side presets whose selection arrives via
        // `SessionConfigValueChanged`.
        let mut mode_control = select_control(
            "mode",
            "Mode",
            SessionConfigCategory::Mode,
            "plan",
            &["plan", "code"],
        );
        mode_control.source = SessionConfigSource::LocalMode;

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::SessionConfigUpdated {
                state: SessionConfigState {
                    hydrated: true,
                    controls: vec![
                        select_control(
                            "model",
                            "Model",
                            SessionConfigCategory::Model,
                            "gpt-5.5",
                            &["gpt-5.4", "gpt-5.5"],
                        ),
                        mode_control,
                    ],
                },
            },
        );

        assert_eq!(ui.session.model, "gpt-5.5");
        assert_eq!(ui.session.mode.as_deref(), Some("plan"));

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::SessionConfigValueChanged {
                control_id: "mode".into(),
                value_id: "code".into(),
                value_label: None,
            },
        );

        assert_eq!(ui.session.mode.as_deref(), Some("code"));
    }

    #[test]
    fn reducer_does_not_sync_legacy_mode_controls_into_summary() {
        // Regression: the dsh agent-preset Mode control (LegacyMode) is
        // re-published with a stale `current_value_label` after a successful
        // `agentPreset.select` because the backend re-emits the control
        // before `SessionConfigValueChanged` lands. If `sync_session_summary`
        // consumes that control, the freshly-selected preset is clobbered back
        // to the previous label in `ui.session.mode`.
        let dir = tempdir().unwrap();
        let mut ui = super::bootstrap::build_initial_ui(dir.path()).unwrap();

        let mut legacy_mode_control = select_control(
            "mode",
            "Mode",
            SessionConfigCategory::Mode,
            "code",
            &["code", "minimal"],
        );
        legacy_mode_control.source = SessionConfigSource::LegacyMode;

        // Publish the controls with the initial preset. Because this is a
        // LegacyMode control, the session summary is NOT synced from the
        // control — the dsh backend emits `SessionConfigValueChanged` once the
        // preset is applied.
        super::reducer::apply_event(
            &mut ui,
            ClientEvent::SessionConfigUpdated {
                state: SessionConfigState {
                    hydrated: true,
                    controls: vec![legacy_mode_control.clone()],
                },
            },
        );
        assert_eq!(ui.session.mode.as_deref(), None);

        // Simulate a successful `agentPreset.select` — the reducer applies the
        // change event.
        super::reducer::apply_event(
            &mut ui,
            ClientEvent::SessionConfigValueChanged {
                control_id: "mode".into(),
                value_id: "minimal".into(),
                value_label: Some("极简".into()),
            },
        );
        assert_eq!(ui.session.mode.as_deref(), Some("极简"));

        // The backend then re-publishes the control with a stale label; this
        // must NOT roll back the freshly-selected preset.
        let mut stale_control = legacy_mode_control;
        stale_control.current_value_id = "minimal".into();
        stale_control.current_value_label = "code".into();
        super::reducer::apply_event(
            &mut ui,
            ClientEvent::SessionConfigUpdated {
                state: SessionConfigState {
                    hydrated: true,
                    controls: vec![stale_control],
                },
            },
        );
        assert_eq!(ui.session.mode.as_deref(), Some("极简"));
    }

    #[test]
    fn session_store_persists_current_model_and_mode() {
        let dir = tempdir().unwrap();
        let store = SessionStore::open(dir.path().join("home").as_path(), dir.path()).unwrap();
        store.create_session("session-a", "gpt-5.4").unwrap();
        store
            .update_session_model_mode("session-a", "gpt-5.5", Some("plan"))
            .unwrap();

        let (model, mode) = store
            .get_session_model_mode("session-a")
            .unwrap()
            .expect("session metadata should exist");
        assert_eq!(model, "gpt-5.5");
        assert_eq!(mode.as_deref(), Some("plan"));
    }

    #[test]
    fn session_store_persists_current_model_provider_and_mode() {
        let dir = tempdir().unwrap();
        let store = SessionStore::open(dir.path().join("home").as_path(), dir.path()).unwrap();
        store.create_session("session-a", "gpt-5.4").unwrap();
        store
            .update_session_model_mode_provider(
                "session-a",
                "kimi-for-coding",
                Some("kimi_code"),
                Some("build"),
            )
            .unwrap();

        let (model, provider, mode) = store
            .get_session_model_provider_mode("session-a")
            .unwrap()
            .expect("session metadata should exist");
        assert_eq!(model, "kimi-for-coding");
        assert_eq!(provider.as_deref(), Some("kimi_code"));
        assert_eq!(mode.as_deref(), Some("build"));
    }

    #[test]
    fn app_paths_create_standard_home_data_dirs() {
        let dir = tempdir().unwrap();
        let paths = AppPaths::from_root(dir.path().join(".kodex"));

        paths.ensure_standard_dirs().unwrap();

        assert!(paths.root().is_dir());
        assert!(paths.config_dir().is_dir());
        assert!(paths.logs_dir().is_dir());
        assert!(paths.sessions_dir().is_dir());
        assert!(paths.attachments_dir().is_dir());
        assert!(paths.workspaces_dir().is_dir());
    }

    #[test]
    fn reducer_keeps_idle_status_for_system_session_metadata() {
        let dir = tempdir().unwrap();
        let mut ui = super::bootstrap::build_initial_ui(dir.path()).unwrap();
        ui.session.status = workspace_model::SessionStatus::Idle;
        let message_count = ui.messages.len();

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::MessageChunk {
                role: workspace_model::MessageRole::System,
                content: "ACP capabilities: loadSession=true, resume_id=none".into(),
            },
        );
        super::reducer::apply_event(
            &mut ui,
            ClientEvent::MessageChunk {
                role: workspace_model::MessageRole::System,
                content: "Connected to ACP workspace D:\\work\\kodex with model Claude-Opus-4.6-1M"
                    .into(),
            },
        );

        assert_eq!(ui.session.status, workspace_model::SessionStatus::Idle);
        assert_eq!(ui.messages.len(), message_count);
    }

    #[test]
    fn reducer_marks_open_tools_interrupted_on_abnormal_turn_finish() {
        let dir = tempdir().unwrap();
        let mut ui = super::bootstrap::build_initial_ui(dir.path()).unwrap();

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolStarted {
                id: "call_refusal".into(),
                parent_id: None,
                name: "PowerShell".into(),
                kind: "shell".into(),
                summary: "正在运行命令".into(),
                is_subagent: false,
                raw_input: None,
            },
        );
        super::reducer::apply_event(
            &mut ui,
            ClientEvent::TurnFinished {
                stop_reason: "refusal".into(),
                detail: None,
            },
        );

        let tool = ui.tools.iter().find(|tool| tool.call_id == "call_refusal");
        assert_eq!(ui.session.status, workspace_model::SessionStatus::Idle);
        assert_eq!(
            tool.map(|tool| &tool.status),
            Some(&ToolStatus::Interrupted)
        );
        assert!(tool.and_then(|tool| tool.error.as_ref()).is_some());
        assert_eq!(
            ui.inspector_sections
                .last()
                .map(|section| section.title.as_str()),
            Some("轮次异常")
        );
    }

    #[test]
    fn reducer_replaces_plan_without_touching_timeline_state() {
        let dir = tempdir().unwrap();
        let mut ui = super::bootstrap::build_initial_ui(dir.path()).unwrap();
        let message_count = ui.messages.len();
        let timeline_count = ui.timeline.len();
        let tool_count = ui.tools.len();

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::PlanUpdated {
                entries: vec![
                    plan_entry(
                        "Read code",
                        AgentPlanEntryPriority::High,
                        AgentPlanEntryStatus::Pending,
                    ),
                    plan_entry(
                        "Make change",
                        AgentPlanEntryPriority::Medium,
                        AgentPlanEntryStatus::InProgress,
                    ),
                ],
            },
        );

        assert_eq!(ui.agent_plan.len(), 2);
        assert_eq!(ui.messages.len(), message_count);
        assert_eq!(ui.timeline.len(), timeline_count);
        assert_eq!(ui.tools.len(), tool_count);

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::PlanUpdated {
                entries: vec![plan_entry(
                    "Verify result",
                    AgentPlanEntryPriority::Low,
                    AgentPlanEntryStatus::Completed,
                )],
            },
        );

        assert_eq!(ui.agent_plan.len(), 1);
        assert_eq!(ui.agent_plan[0].content, "Verify result");
        assert_eq!(ui.messages.len(), message_count);
        assert_eq!(ui.timeline.len(), timeline_count);
        assert_eq!(ui.tools.len(), tool_count);

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::TurnFinished {
                stop_reason: "end_turn".into(),
                detail: None,
            },
        );
        assert!(ui.agent_plan.is_empty());

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::PlanUpdated {
                entries: vec![plan_entry(
                    "Interrupted task",
                    AgentPlanEntryPriority::Low,
                    AgentPlanEntryStatus::Pending,
                )],
            },
        );

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::Interrupted {
                reason: "disconnected".into(),
            },
        );
        assert!(ui.agent_plan.is_empty());
    }

    #[test]
    fn reducer_projects_codebuddy_task_tools_into_agent_plan() {
        let dir = tempdir().unwrap();
        let mut ui = super::bootstrap::build_initial_ui(dir.path()).unwrap();

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolStarted {
                id: "create-1".into(),
                parent_id: None,
                name: "TaskCreate".into(),
                kind: "TaskCreate".into(),
                summary: "Create task".into(),
                is_subagent: false,
                raw_input: Some(
                    r#"{"subject":"定位日志事件","description":"查看日志中的任务事件"}"#
                        .replace('\\', "")
                        .into(),
                ),
            },
        );
        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolCompleted {
                id: "create-1".into(),
                name: Some("TaskCreate".into()),
                outcome: "Task #1 created successfully: 定位日志事件".into(),
                raw_output: Some("Task #1 created successfully: 定位日志事件".into()),
                terminal_output: None,
            },
        );

        assert_eq!(ui.agent_plan.len(), 1);
        assert_eq!(ui.agent_plan[0].id.as_deref(), Some("1"));
        assert_eq!(ui.agent_plan[0].content, "定位日志事件");
        assert_eq!(ui.agent_plan[0].status, AgentPlanEntryStatus::Pending);

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolStarted {
                id: "update-1".into(),
                parent_id: None,
                name: "TaskUpdate".into(),
                kind: "TaskUpdate".into(),
                summary: "Update task".into(),
                is_subagent: false,
                raw_input: Some(
                    r#"{"taskId":"1","status":"in_progress"}"#.replace('\\', "").into(),
                ),
            },
        );
        assert_eq!(ui.agent_plan[0].status, AgentPlanEntryStatus::InProgress);

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolStarted {
                id: "update-2".into(),
                parent_id: None,
                name: "TaskUpdate".into(),
                kind: "TaskUpdate".into(),
                summary: "Update task".into(),
                is_subagent: false,
                raw_input: Some(r#"{"taskId":"1","status":"completed"}"#.replace('\\', "").into()),
            },
        );
        assert_eq!(ui.agent_plan[0].status, AgentPlanEntryStatus::Completed);

        ui.agent_plan.clear();
        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolStarted {
                id: "update-3".into(),
                parent_id: None,
                name: "TaskUpdate".into(),
                kind: "TaskUpdate".into(),
                summary: "Update task".into(),
                is_subagent: false,
                raw_input: Some(
                    r#"{"taskId":"1","status":"in_progress"}"#.replace('\\', "").into(),
                ),
            },
        );
        assert_eq!(ui.agent_plan[0].content, "定位日志事件");
        assert_eq!(ui.agent_plan[0].status, AgentPlanEntryStatus::InProgress);
    }

    #[test]
    fn reducer_keeps_codebuddy_task_names_from_final_updates() {
        let dir = tempdir().unwrap();
        let mut ui = super::bootstrap::build_initial_ui(dir.path()).unwrap();

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolStarted {
                id: "create-2".into(),
                parent_id: None,
                name: "TaskCreate".into(),
                kind: "TaskCreate".into(),
                summary: "TaskCreate".into(),
                is_subagent: false,
                raw_input: Some("{}".into()),
            },
        );
        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolUpdated {
                id: "create-2".into(),
                parent_id: None,
                name: None,
                kind: None,
                summary: Some("Task #2 created successfully: 修复任务名展示".into()),
                is_subagent: false,
                raw_input: Some(
                    r#"{"subject":"修复任务名展示","description":"不要显示 Task #2"}"#
                        .replace('\\', "")
                        .into(),
                ),
                raw_output: Some("Task #2 created successfully: 修复任务名展示".into()),
                terminal_output: None,
                is_partial: false,
            },
        );
        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolCompleted {
                id: "create-2".into(),
                name: None,
                outcome: "Task #2 created successfully: 修复任务名展示".into(),
                raw_output: Some("Task #2 created successfully: 修复任务名展示".into()),
                terminal_output: None,
            },
        );

        assert_eq!(ui.agent_plan.len(), 1);
        assert_eq!(ui.agent_plan[0].id.as_deref(), Some("2"));
        assert_eq!(ui.agent_plan[0].content, "修复任务名展示");

        ui.tools[0].name = "Tool".into();
        ui.agent_plan.clear();

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolStarted {
                id: "update-2".into(),
                parent_id: None,
                name: "TaskUpdate".into(),
                kind: "TaskUpdate".into(),
                summary: "TaskUpdate".into(),
                is_subagent: false,
                raw_input: Some("{}".into()),
            },
        );
        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolUpdated {
                id: "update-2".into(),
                parent_id: None,
                name: None,
                kind: None,
                summary: Some("Updated task #2 status".into()),
                is_subagent: false,
                raw_input: Some(
                    r#"{"taskId":"2","status":"in_progress"}"#.replace('\\', "").into(),
                ),
                raw_output: Some("Updated task #2 status".into()),
                terminal_output: None,
                is_partial: false,
            },
        );

        assert_eq!(ui.agent_plan.len(), 1);
        assert_eq!(ui.agent_plan[0].content, "修复任务名展示");
        assert_eq!(ui.agent_plan[0].status, AgentPlanEntryStatus::InProgress);
    }

    #[test]
    fn reducer_projects_codebuddy_todo_write_into_agent_plan() {
        let dir = tempdir().unwrap();
        let mut ui = super::bootstrap::build_initial_ui(dir.path()).unwrap();

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolStarted {
                id: "todo-1".into(),
                parent_id: None,
                name: "todo: todo write".into(),
                kind: "tool".into(),
                summary: "todo: todo write".into(),
                is_subagent: false,
                raw_input: Some(
                    serde_json::json!({
                        "content": "- [ ] 查看当前 ci.yml 文件内容\n- [ ] 理解现有部署流程（测试服务器配置）\n- [x] 添加 release 分支判断逻辑"
                    })
                    .to_string(),
                ),
            },
        );

        assert_eq!(ui.agent_plan.len(), 3);
        assert_eq!(ui.agent_plan[0].content, "查看当前 ci.yml 文件内容");
        assert_eq!(ui.agent_plan[0].status, AgentPlanEntryStatus::Pending);
        assert_eq!(ui.agent_plan[2].content, "添加 release 分支判断逻辑");
        assert_eq!(ui.agent_plan[2].status, AgentPlanEntryStatus::Completed);

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolUpdated {
                id: "todo-1".into(),
                parent_id: None,
                name: None,
                kind: None,
                summary: Some("Updated (107 chars)".into()),
                is_subagent: false,
                raw_input: None,
                raw_output: None,
                terminal_output: None,
                is_partial: false,
            },
        );

        assert_eq!(ui.agent_plan.len(), 3);
        assert_eq!(
            ui.agent_plan[1].content,
            "理解现有部署流程（测试服务器配置）"
        );
    }

    #[test]
    fn reducer_caps_large_tool_payloads_kept_in_ui_state() {
        let dir = tempdir().unwrap();
        let mut ui = super::bootstrap::build_initial_ui(dir.path()).unwrap();
        let huge = "x".repeat(128 * 1024);

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolUpdated {
                id: "read-large".into(),
                parent_id: None,
                name: Some("Read".into()),
                kind: Some("read".into()),
                summary: Some("Read large file".into()),
                is_subagent: false,
                raw_input: Some(huge.clone()),
                raw_output: Some(huge.clone()),
                terminal_output: Some(TerminalOutput {
                    exit_code: Some(0),
                    output: huge,
                }),
                is_partial: false,
            },
        );

        let tool = ui.tools.first().expect("tool should be recorded");
        assert!(tool.raw_input.as_deref().unwrap_or_default().len() < 20 * 1024);
        assert!(tool.raw_output.as_deref().unwrap_or_default().len() < 36 * 1024);
        assert!(
            tool.terminal_output
                .as_ref()
                .map(|output| output.output.len())
                .unwrap_or_default()
                < 36 * 1024
        );
    }

    #[test]
    fn reducer_attaches_fs_write_diff_without_duplicate_tools() {
        let dir = tempdir().unwrap();
        let mut ui = super::bootstrap::build_initial_ui(dir.path()).unwrap();
        ui.tools.clear();
        ui.timeline.clear();

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolDiff {
                id: "tool-edit-1".into(),
                path: "d:/work/kodex/AGENTS.md".into(),
                old_text: Some("old section".into()),
                new_text: "new section".into(),
            },
        );

        assert_eq!(ui.tools.len(), 1);
        assert!(ui.session_changes.is_empty());

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolDiff {
                id: "fs_write:d:\\work\\kodex\\AGENTS.md".into(),
                path: "d:\\work\\kodex\\AGENTS.md".into(),
                old_text: Some("before\nold section\nafter\n".into()),
                new_text: "before\nnew section\nafter\n".into(),
            },
        );

        assert_eq!(ui.tools.len(), 1);
        assert!(ui.session_changes.is_empty());
        assert_eq!(ui.tools[0].diff_previews.len(), 1);

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolDiff {
                id: "tool-edit-2".into(),
                path: "d:/work/kodex/AGENTS.md".into(),
                old_text: Some("after".into()),
                new_text: "done".into(),
            },
        );
        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolDiff {
                id: "fs_write:d:\\work\\kodex\\AGENTS.md".into(),
                path: "d:\\work\\kodex\\AGENTS.md".into(),
                old_text: Some("before\nnew section\nafter\n".into()),
                new_text: "before\nnew section\ndone\n".into(),
            },
        );

        assert_eq!(ui.tools.len(), 2);
        assert!(ui.session_changes.is_empty());
        let first_tool_added = ui.tools[0].diff_previews[0].hunks[0]
            .lines
            .iter()
            .filter(|line| line.kind == DiffLineKind::Added)
            .map(|line| line.content.as_str())
            .collect::<Vec<_>>();
        let second_tool_added = ui.tools[1].diff_previews[0].hunks[0]
            .lines
            .iter()
            .filter(|line| line.kind == DiffLineKind::Added)
            .map(|line| line.content.as_str())
            .collect::<Vec<_>>();
        assert_eq!(first_tool_added, vec!["new section"]);
        assert_eq!(second_tool_added, vec!["done"]);

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolDiff {
                id: "fs_write:\\\\?\\D:\\work\\kodex\\AGENTS.md".into(),
                path: "\\\\?\\D:\\work\\kodex\\AGENTS.md".into(),
                old_text: Some("before\nnew section\ndone\n".into()),
                new_text: "before\nnew section\nfinal\n".into(),
            },
        );

        assert!(ui.session_changes.is_empty());
        let final_tool_added = ui.tools[1].diff_previews[0].hunks[0]
            .lines
            .iter()
            .filter(|line| line.kind == DiffLineKind::Added)
            .map(|line| line.content.as_str())
            .collect::<Vec<_>>();
        assert_eq!(final_tool_added, vec!["final"]);
    }

    #[test]
    fn reducer_attaches_raw_unified_diff_preview_to_tool_card() {
        let dir = tempdir().unwrap();
        let mut ui = super::bootstrap::build_initial_ui(dir.path()).unwrap();
        ui.tools.clear();
        ui.timeline.clear();

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolDiffPreview {
                id: "edit-raw-diff".into(),
                path: "src/main.rs".into(),
                hunks: vec![DiffHunk {
                    heading: "@@ -1,2 +1,3 @@".into(),
                    lines: vec![
                        DiffLine {
                            kind: DiffLineKind::Context,
                            content: "fn main() {".into(),
                        },
                        DiffLine {
                            kind: DiffLineKind::Removed,
                            content: "    old();".into(),
                        },
                        DiffLine {
                            kind: DiffLineKind::Added,
                            content: "    new();".into(),
                        },
                        DiffLine {
                            kind: DiffLineKind::Added,
                            content: "    done();".into(),
                        },
                    ],
                }],
            },
        );

        assert_eq!(ui.tools.len(), 1);
        assert_eq!(ui.tools[0].diff_previews.len(), 1);
        let lines = &ui.tools[0].diff_previews[0].hunks[0].lines;
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.kind == DiffLineKind::Added)
                .count(),
            2
        );
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.kind == DiffLineKind::Removed)
                .count(),
            1
        );
    }

    #[test]
    fn manual_editor_save_does_not_update_agent_session_changes() {
        let dir = tempdir().unwrap();
        let mut app = test_app(&dir);

        app.record_manual_editor_save(
            "src/main.ts",
            Some("before\n".into()),
            "agent edit\n".into(),
        );
        app.record_manual_editor_save(
            "src/main.ts",
            Some("agent edit\n".into()),
            "manual edit\n".into(),
        );

        assert!(app.ui.session_changes.is_empty());
        assert!(app.ui.review_changes.is_empty());
    }

    #[test]
    fn manual_editor_save_is_separate_from_current_turn_changes() {
        let dir = tempdir().unwrap();
        let mut app = test_app(&dir);

        app.record_manual_editor_save(
            "src/new.ts",
            Some("before\n".into()),
            "before\nextra\n".into(),
        );

        assert!(app.ui.session_changes.is_empty());
        assert!(app.ui.review_changes.is_empty());
    }

    #[test]
    fn manual_editor_save_revert_does_not_create_agent_changes() {
        let dir = tempdir().unwrap();
        let mut app = test_app(&dir);

        app.record_manual_editor_save("src/main.ts", Some("before\n".into()), "after\n".into());
        app.record_manual_editor_save("src/main.ts", Some("after\n".into()), "before\n".into());

        assert!(app.ui.session_changes.is_empty());
    }

    #[test]
    fn manual_editor_save_line_ending_only_diff_does_not_create_agent_changes() {
        let dir = tempdir().unwrap();
        let mut app = test_app(&dir);

        app.record_manual_editor_save(
            "src/main.ts",
            Some("alpha\nbeta\n".into()),
            "alpha\nchanged\n".into(),
        );
        app.record_manual_editor_save(
            "src/main.ts",
            Some("alpha\nchanged\n".into()),
            "alpha\r\nbeta\r\n".into(),
        );

        assert!(app.ui.session_changes.is_empty());
    }

    #[test]
    fn reducer_skips_tool_diff_preview_when_old_text_is_missing() {
        let dir = tempdir().unwrap();
        let mut ui = super::bootstrap::build_initial_ui(dir.path()).unwrap();
        ui.tools.clear();
        ui.timeline.clear();

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolDiff {
                id: "tool-edit-missing-old".into(),
                path: "d:/work/kodex/storyboard.ts".into(),
                old_text: None,
                new_text: "line 1\nline 2\n".into(),
            },
        );

        let tool = ui.tools.first().expect("tool should exist");
        assert_eq!(tool.call_id, "tool-edit-missing-old");
        assert_eq!(tool.diff_paths.len(), 0);
        assert_eq!(tool.diff_previews.len(), 0);
    }

    #[test]
    fn reducer_shows_created_tool_diff_when_old_text_is_explicitly_empty() {
        let dir = tempdir().unwrap();
        let mut ui = super::bootstrap::build_initial_ui(dir.path()).unwrap();
        ui.tools.clear();
        ui.timeline.clear();

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolDiff {
                id: "tool-write-created".into(),
                path: "src/new.ts".into(),
                old_text: Some(String::new()),
                new_text: "export const value = 1;\n".into(),
            },
        );

        let tool = ui.tools.first().expect("tool should exist");
        assert_eq!(tool.call_id, "tool-write-created");
        assert_eq!(tool.diff_paths.len(), 1);
        assert_eq!(tool.diff_previews.len(), 1);
        assert_eq!(
            tool.diff_previews[0]
                .hunks
                .iter()
                .flat_map(|hunk| &hunk.lines)
                .filter(|line| line.kind == DiffLineKind::Added)
                .count(),
            1
        );
        assert_eq!(
            tool.diff_previews[0]
                .hunks
                .iter()
                .flat_map(|hunk| &hunk.lines)
                .filter(|line| line.kind == DiffLineKind::Removed)
                .count(),
            0
        );
    }

    #[test]
    fn reducer_does_not_replace_good_preview_with_fragment_old_text() {
        let dir = tempdir().unwrap();
        let mut ui = super::bootstrap::build_initial_ui(dir.path()).unwrap();
        ui.tools.clear();
        ui.timeline.clear();

        let old_text = (0..60)
            .map(|line| {
                if line == 30 {
                    "expect(page.locator('.chat')).toBeVisible();".to_string()
                } else {
                    format!("line {line}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let new_text = old_text.replace(
            "expect(page.locator('.chat')).toBeVisible();",
            "expect(page.locator('#bottom-chat-panel')).toBeVisible();",
        );

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolDiff {
                id: "tool-edit-fragment".into(),
                path: "app-smoke.spec.ts".into(),
                old_text: Some(old_text),
                new_text: new_text.clone(),
            },
        );

        let initial_hunks = ui.tools[0].diff_previews[0].hunks.clone();
        let initial_added = initial_hunks
            .iter()
            .flat_map(|hunk| &hunk.lines)
            .filter(|line| line.kind == DiffLineKind::Added)
            .count();
        assert_eq!(initial_added, 1);

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolDiff {
                id: "tool-edit-fragment".into(),
                path: "app-smoke.spec.ts".into(),
                old_text: Some("toBeVisible();".into()),
                new_text,
            },
        );

        assert_eq!(ui.tools[0].diff_previews[0].hunks, initial_hunks);
    }

    #[test]
    fn reducer_does_not_replace_good_preview_with_synthetic_full_file_addition() {
        let dir = tempdir().unwrap();
        let mut ui = super::bootstrap::build_initial_ui(dir.path()).unwrap();
        ui.tools.clear();
        ui.timeline.clear();

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolDiff {
                id: "tool-edit-exact".into(),
                path: "smokeTest/tests/app-smoke.spec.ts".into(),
                old_text: Some("const first = 1;\nconst second = 2;\n".into()),
                new_text: "const first = 1;\nconst second = 2;\nconst third = 3;\n".into(),
            },
        );

        let initial_hunks = ui.tools[0].diff_previews[0].hunks.clone();
        let initial_added = initial_hunks
            .iter()
            .flat_map(|hunk| &hunk.lines)
            .filter(|line| line.kind == DiffLineKind::Added)
            .count();
        assert_eq!(initial_added, 1);

        let whole_file_text = (1..=870)
            .map(|line| format!("line {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolDiff {
                id: "fs_write:smokeTest/tests/app-smoke.spec.ts".into(),
                path: "smokeTest/tests/app-smoke.spec.ts".into(),
                old_text: None,
                new_text: whole_file_text,
            },
        );

        assert_eq!(ui.tools[0].diff_previews[0].hunks, initial_hunks);
        assert!(
            ui.session_changes.is_empty(),
            "synthetic full-file fallback should not create a bogus +870 session change"
        );
    }

    #[test]
    fn reducer_does_not_replace_good_preview_with_synthetic_fragment_to_full_file_diff() {
        let dir = tempdir().unwrap();
        let mut ui = super::bootstrap::build_initial_ui(dir.path()).unwrap();
        ui.tools.clear();
        ui.timeline.clear();

        let fragment_old =
            "async function openPromptPanel(page: Page) {\n  await openPromptPanel(page);\n}\n";
        let fragment_new = "\
async function openPromptPanel(page: Page) {
  await openPromptPanel(page);
}

async function clickCanvasNewMenuItem(page: Page, itemText: string) {
  await page.getByText(itemText, { exact: true }).click();
}
";
        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolDiff {
                id: "tool-edit-fragment-to-fragment".into(),
                path: "smokeTest/tests/app-smoke.spec.ts".into(),
                old_text: Some(fragment_old.into()),
                new_text: fragment_new.into(),
            },
        );

        let initial_hunks = ui.tools[0].diff_previews[0].hunks.clone();
        let initial_added = initial_hunks
            .iter()
            .flat_map(|hunk| &hunk.lines)
            .filter(|line| line.kind == DiffLineKind::Added)
            .count();
        assert_eq!(initial_added, 4);

        let whole_file_text = (1..=890)
            .map(|line| format!("line {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolDiff {
                id: "fs_write:smokeTest/tests/app-smoke.spec.ts".into(),
                path: "smokeTest/tests/app-smoke.spec.ts".into(),
                old_text: Some(fragment_new.into()),
                new_text: whole_file_text,
            },
        );

        assert_eq!(ui.tools[0].diff_previews[0].hunks, initial_hunks);
        assert!(
            ui.session_changes.is_empty(),
            "synthetic fragment-to-full-file diff should not create a bogus +890 session change"
        );
    }

    #[test]
    fn reducer_uses_trustworthy_synthetic_fs_write_to_restore_tool_card_preview() {
        let dir = tempdir().unwrap();
        let mut ui = super::bootstrap::build_initial_ui(dir.path()).unwrap();
        ui.tools.clear();
        ui.timeline.clear();

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolDiff {
                id: "tool-edit-exact".into(),
                path: "smokeTest/tests/app-smoke.spec.ts".into(),
                old_text: Some("line a\nline b\n".into()),
                new_text: "line a\nline b\nline c\n".into(),
            },
        );
        let initial_hunks = ui.tools[0].diff_previews[0].hunks.clone();

        let whole_old_text = (1..=904)
            .map(|line| {
                if line == 120 {
                    "old target".to_string()
                } else {
                    format!("line {line}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let whole_new_text = whole_old_text.replace("old target", "new target\nextra target");
        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolDiff {
                id: "fs_write:smokeTest/tests/app-smoke.spec.ts".into(),
                path: "smokeTest/tests/app-smoke.spec.ts".into(),
                old_text: Some(whole_old_text),
                new_text: whole_new_text,
            },
        );

        assert_ne!(ui.tools[0].diff_previews[0].hunks, initial_hunks);
        let added = ui.tools[0].diff_previews[0]
            .hunks
            .iter()
            .flat_map(|hunk| &hunk.lines)
            .filter(|line| line.kind == DiffLineKind::Added)
            .count();
        let removed = ui.tools[0].diff_previews[0]
            .hunks
            .iter()
            .flat_map(|hunk| &hunk.lines)
            .filter(|line| line.kind == DiffLineKind::Removed)
            .count();
        assert_eq!(added, 2);
        assert_eq!(removed, 1);
    }

    #[test]
    fn reducer_ignores_noop_fs_write_diff() {
        let dir = tempdir().unwrap();
        let mut ui = super::bootstrap::build_initial_ui(dir.path()).unwrap();
        ui.tools.clear();
        ui.timeline.clear();

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolDiff {
                id: "fs_write:notes.txt".into(),
                path: "notes.txt".into(),
                old_text: Some("same\ncontent\n".into()),
                new_text: "same\ncontent\n".into(),
            },
        );

        assert!(ui.session_changes.is_empty());
        assert!(ui.tools.is_empty());
    }

    #[test]
    #[ignore = "mock-agent startup handshake timing is flaky under parallel test runs"]
    fn idle_session_can_switch_agent_provided_model() {
        let dir = tempdir().unwrap();
        let mut app = test_app(&dir);

        for _ in 0..100 {
            app.poll_prompt_progress();
            if app
                .ui
                .session_config
                .controls
                .iter()
                .any(|control| control.category == SessionConfigCategory::Model)
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }

        assert!(
            app.ui
                .session_config
                .controls
                .iter()
                .any(|control| control.category == SessionConfigCategory::Model),
            "mock agent should expose a model selector"
        );

        app.set_session_config_control("model", "mock-smart", None)
            .unwrap();

        assert_eq!(app.ui.session.model, "Mock Smart");
    }

    #[test]
    fn bootstrap_replaces_stale_persisted_session_agent_label() {
        let dir = tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let app_paths = AppPaths::from_root(dir.path().join("home").join(".kodex"));
        let store = SessionStore::open(app_paths.root(), &workspace).unwrap();
        let session_id = uuid::Uuid::new_v4().to_string();
        store.create_session(&session_id, "Agent default").unwrap();
        store
            .update_session_agent_cli(&session_id, "goose")
            .unwrap();
        drop(store);

        let app = Application::bootstrap_with_app_paths(
            &workspace,
            "codebuddy --acp",
            app_paths.clone(),
            None,
        )
        .unwrap();

        assert_eq!(app.ui.session.id.to_string(), session_id);
        assert_eq!(app.ui.session.agent_cli.as_deref(), Some("CodeBuddy"));
        assert!(!app.agent_command.to_lowercase().contains("goose"));
        assert!(app.agent_command.to_lowercase().contains("codebuddy"));

        let reopened_store = SessionStore::open(app_paths.root(), &workspace).unwrap();
        let sessions = reopened_store.list_sessions().unwrap();
        assert_eq!(sessions[0].agent_cli.as_deref(), Some("CodeBuddy"));
    }

    #[test]
    fn creating_session_uses_new_agent_session_and_agent_default_model() {
        let dir = tempdir().unwrap();
        let mut app = test_app(&dir);

        wait_for_control(&mut app, SessionConfigCategory::Model);
        app.set_session_config_control("model", "mock-smart", None)
            .unwrap();
        assert_eq!(app.ui.session.model, "Mock Smart");

        app.session_create(None, None).unwrap();

        assert_eq!(app.ui.session.model, "Agent default");
        assert!(app.ui.session_config.controls.is_empty());

        wait_for_control(&mut app, SessionConfigCategory::Model);

        assert_eq!(app.ui.session.model, "Mock Fast");
        let model_control = app
            .ui
            .session_config
            .controls
            .iter()
            .find(|control| control.category == SessionConfigCategory::Model)
            .expect("new session should receive model state from session/new");
        assert_eq!(model_control.current_value_id, "mock-fast");
        assert!(
            model_control
                .choices
                .iter()
                .all(|choice| choice.id != "mock-loaded"),
            "new session must not use session/load model state"
        );
    }

    #[test]
    fn switching_back_to_empty_session_reuses_live_runtime_without_resume() {
        let dir = tempdir().unwrap();
        let mut app = test_app(&dir);

        wait_for_control(&mut app, SessionConfigCategory::Model);
        let original_session_id = app.ui.session.id.to_string();

        app.session_create(None, None).unwrap();
        let empty_session_id = app.ui.session.id.to_string();
        wait_for_control(&mut app, SessionConfigCategory::Model);

        let store =
            SessionStore::open(&dir.path().join("home").join(".kodex"), dir.path()).unwrap();
        assert!(
            store
                .get_acp_session_id(&empty_session_id)
                .unwrap()
                .is_some(),
            "session/new should have persisted a transient ACP id before any prompt"
        );
        assert!(
            !store.session_has_activity(&empty_session_id).unwrap(),
            "new session should still be locally empty before the first prompt"
        );
        drop(store);

        app.session_switch(&original_session_id).unwrap();
        wait_for_control(&mut app, SessionConfigCategory::Model);

        app.session_switch(&empty_session_id).unwrap();
        wait_for_control(&mut app, SessionConfigCategory::Model);

        assert_eq!(app.ui.session.id.to_string(), empty_session_id);
        let store =
            SessionStore::open(&dir.path().join("home").join(".kodex"), dir.path()).unwrap();
        assert!(
            store
                .get_acp_session_id(&empty_session_id)
                .unwrap()
                .is_some(),
            "live empty sessions can keep their transient ACP id because no restore is needed"
        );
        let model_control = app
            .ui
            .session_config
            .controls
            .iter()
            .find(|control| control.category == SessionConfigCategory::Model)
            .expect("live empty runtime should retain model state");
        assert!(
            model_control
                .choices
                .iter()
                .all(|choice| choice.id != "mock-loaded"),
            "live empty runtime should be reused without session/load"
        );
    }

    #[test]
    fn local_mode_survives_session_config_refresh() {
        let dir = tempdir().unwrap();
        let mut ui = super::bootstrap::build_initial_ui(dir.path()).unwrap();
        ui.session.mode = Some("Build".into());

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::SessionConfigUpdated {
                state: SessionConfigState {
                    hydrated: true,
                    controls: vec![local_mode_control("plan")],
                },
            },
        );

        assert_eq!(ui.session.mode.as_deref(), Some("Build"));
        let mode_control = ui
            .session_config
            .controls
            .iter()
            .find(|control| control.category == SessionConfigCategory::Mode)
            .expect("mode control should exist");
        assert_eq!(mode_control.current_value_id, "build");
    }

    #[test]
    fn default_build_mode_persists_across_application_bootstrap() {
        let dir = tempdir().unwrap();

        {
            let mut app = test_app(&dir);
            wait_for_control(&mut app, SessionConfigCategory::Mode);
            assert_eq!(app.ui.session.mode.as_deref(), Some("Build"));
        }

        let mut reopened = test_app(&dir);
        wait_for_control(&mut reopened, SessionConfigCategory::Mode);

        assert_eq!(reopened.ui.session.mode.as_deref(), Some("Build"));
    }

    #[test]
    fn selected_model_persists_across_application_bootstrap() {
        let dir = tempdir().unwrap();

        {
            let mut app = test_app(&dir);
            wait_for_control(&mut app, SessionConfigCategory::Model);
            app.set_session_config_control("model", "mock-smart", None)
                .unwrap();
            assert_eq!(app.ui.session.model, "Mock Smart");
        }

        let mut reopened = test_app(&dir);
        wait_for_control(&mut reopened, SessionConfigCategory::Model);

        assert_eq!(reopened.ui.session.model, "Mock Smart");
        let model_control = reopened
            .ui
            .session_config
            .controls
            .iter()
            .find(|control| control.category == SessionConfigCategory::Model)
            .expect("model control should exist after bootstrap");
        assert_eq!(model_control.current_value_id, "mock-smart");

        let app_root = dir.path().join("home").join(".kodex");
        let store = SessionStore::open(&app_root, dir.path()).unwrap();
        let (model, _) = store
            .get_session_model_mode(&reopened.ui.session.id.to_string())
            .unwrap()
            .expect("session metadata should exist");
        assert_eq!(model, "Mock Smart");
    }

    #[test]
    fn permission_resolution_completes_permission_tool() {
        let dir = tempdir().unwrap();
        let mut ui = super::bootstrap::build_initial_ui(dir.path()).unwrap();

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolPermissionRequest {
                id: "perm-1".into(),
                name: "Read".into(),
                options: vec![],
                details: None,
                input: None,
            },
        );
        let tool = ui
            .tools
            .iter()
            .find(|tool| tool.call_id == "perm-1")
            .expect("permission tool should exist");
        assert_eq!(tool.status, ToolStatus::Running);
        assert_eq!(
            ui.session.status,
            workspace_model::SessionStatus::WaitingForTool
        );

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolPermissionResolved {
                id: "perm-1".into(),
                outcome: "Permission selected: Allow".into(),
            },
        );

        let tool = ui
            .tools
            .iter()
            .find(|tool| tool.call_id == "perm-1")
            .expect("permission tool should exist");
        assert_eq!(tool.status, ToolStatus::Succeeded);
        assert!(tool.permission_options.is_empty());
        assert_eq!(
            tool.permission_decision.as_deref(),
            Some("Permission selected: Allow")
        );
    }

    #[test]
    fn permission_resolution_without_visible_request_is_ignored() {
        let dir = tempdir().unwrap();
        let mut ui = super::bootstrap::build_initial_ui(dir.path()).unwrap();

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolPermissionResolved {
                id: "auto-perm".into(),
                outcome: "Permission selected: Allow".into(),
            },
        );

        assert!(
            ui.tools
                .iter()
                .all(|tool| tool.call_id.as_str() != "auto-perm")
        );
        assert!(
            ui.timeline
                .iter()
                .all(|item| !matches!(item, workspace_model::TimelineItem::Tool(_)))
        );
    }

    #[test]
    fn bootstrap_interrupts_persisted_running_tools() {
        let dir = tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let app_paths = AppPaths::from_root(dir.path().join("home").join(".kodex"));
        let store = SessionStore::open(app_paths.root(), &workspace).unwrap();
        let session_id = uuid::Uuid::new_v4().to_string();
        store.create_session(&session_id, "Agent default").unwrap();

        let tool = workspace_model::ToolInvocation {
            id: uuid::Uuid::new_v4(),
            call_id: "call-running-1".into(),
            parent_call_id: None,
            name: "Explore".into(),
            kind: "Explore".into(),
            summary: "Explore model persistence".into(),
            status: ToolStatus::Running,
            is_subagent: false,
            detail_text: String::new(),
            logs: Vec::new(),
            diff_paths: Vec::new(),
            diff_previews: Vec::new(),
            raw_input: None,
            raw_output: None,
            terminal_output: None,
            error: None,
            permission_options: Vec::new(),
            permission_input: None,
            permission_decision: None,
            can_stop: false,
            stop_kind: None,
            stop_status: None,
            screenshots: Vec::new(),
        };
        store.insert_tool(&session_id, &tool, 1).unwrap();
        drop(store);

        let app = Application::bootstrap_with_app_paths(
            &workspace,
            mock_agent_command(),
            app_paths.clone(),
            None,
        )
        .unwrap();

        assert_eq!(app.ui.tools.len(), 1);
        assert_eq!(app.ui.tools[0].status, ToolStatus::Interrupted);
        assert_eq!(
            app.ui.tools[0].error.as_deref(),
            Some("上次会话结束前未完成")
        );

        let reopened_store = SessionStore::open(app_paths.root(), &workspace).unwrap();
        let (_, persisted_tools, _) = reopened_store.load_session(&session_id).unwrap();
        assert_eq!(persisted_tools.len(), 1);
        assert_eq!(persisted_tools[0].status, ToolStatus::Interrupted);
    }

    #[test]
    fn session_file_diff_matches_absolute_and_relative_workspace_paths() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let mut app = test_app(&dir);
        app.ui.session_changes = vec![SessionFileChange {
            path: "src/main.rs".into(),
            change_type: FileChangeType::Modified,
            old_text: Some("old\n".into()),
            new_text: "new\n".into(),
            added_lines: 1,
            removed_lines: 1,
            timestamp: "1".into(),
        }];

        let relative = app.session_file_diff("src/main.rs").unwrap();
        let absolute_path = dir.path().join("src/main.rs").display().to_string();
        let absolute = app.session_file_diff(&absolute_path).unwrap();

        assert_eq!(relative.path, "src/main.rs");
        assert_eq!(absolute.path, "src/main.rs");
    }

    #[test]
    fn session_file_diff_also_resolves_review_changes() {
        let dir = tempdir().unwrap();
        let mut app = test_app(&dir);
        app.ui.review_changes = vec![SessionFileChange {
            path: "src/lib.rs".into(),
            change_type: FileChangeType::Modified,
            old_text: Some("old\n".into()),
            new_text: "new\n".into(),
            added_lines: 1,
            removed_lines: 1,
            timestamp: "1".into(),
        }];

        let change = app.session_file_diff("src/lib.rs").unwrap();
        assert_eq!(change.new_text, "new\n");
        assert!(app.session_file_diff("src/missing.rs").is_err());
    }

    #[test]
    fn session_turn_file_diff_resolves_by_message_and_path() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let mut app = test_app(&dir);
        let message_id = uuid::Uuid::new_v4();
        app.ui.turn_changes = vec![workspace_model::TurnFileChanges {
            message_id,
            changes: vec![SessionFileChange {
                path: "src/main.rs".into(),
                change_type: FileChangeType::Modified,
                old_text: Some("old\n".into()),
                new_text: "new\n".into(),
                added_lines: 1,
                removed_lines: 1,
                timestamp: "1".into(),
            }],
        }];

        let relative = app
            .session_turn_file_diff(&message_id.to_string(), "src/main.rs")
            .unwrap();
        assert_eq!(relative.new_text, "new\n");
        assert_eq!(relative.old_text.as_deref(), Some("old\n"));

        let absolute_path = dir.path().join("src/main.rs").display().to_string();
        let absolute = app
            .session_turn_file_diff(&message_id.to_string(), &absolute_path)
            .unwrap();
        assert_eq!(absolute.path, "src/main.rs");

        assert!(
            app.session_turn_file_diff(&message_id.to_string(), "src/missing.rs")
                .is_err()
        );
        assert!(
            app.session_turn_file_diff(&uuid::Uuid::new_v4().to_string(), "src/main.rs")
                .is_err()
        );
    }

    fn test_app(dir: &tempfile::TempDir) -> Application {
        Application::bootstrap_with_app_paths(
            dir.path(),
            mock_agent_command(),
            AppPaths::from_root(dir.path().join("home").join(".kodex")),
            None,
        )
        .unwrap()
    }

    #[test]
    fn lightweight_snapshot_carries_history_window_metadata() {
        let dir = tempdir().unwrap();
        let mut app = test_app(&dir);
        app.history_total_count = 500;
        app.history_earliest_seq = Some(301);

        let snapshot = app.lightweight_ui_snapshot();
        assert_eq!(snapshot.history_total, 500);
        assert_eq!(snapshot.history_earliest_seq, Some(301));
    }

    fn mock_agent_command() -> String {
        static BINARY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        let path = BINARY.get_or_init(|| {
            let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
            let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .and_then(|path| path.parent())
                .expect("app-core should live under crates/app-core")
                .join("Cargo.toml");
            let status = std::process::Command::new(&cargo)
                .arg("build")
                .arg("--manifest-path")
                .arg(&manifest)
                .arg("-p")
                .arg("mock-acp-agent")
                .arg("--quiet")
                .status()
                .expect("failed to invoke cargo build for mock-acp-agent");
            assert!(status.success(), "cargo build -p mock-acp-agent failed");
            let target_dir = std::env::var("CARGO_TARGET_DIR").unwrap_or_else(|_| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .parent()
                    .and_then(|path| path.parent())
                    .expect("workspace root")
                    .join("target")
                    .to_string_lossy()
                    .into_owned()
            });
            let exe = if cfg!(windows) {
                "mock-acp-agent.exe"
            } else {
                "mock-acp-agent"
            };
            let binary = std::path::Path::new(&target_dir).join("debug").join(exe);
            assert!(
                binary.exists(),
                "mock-acp-agent binary not found at {}",
                binary.display()
            );
            binary.to_string_lossy().into_owned()
        });
        shell_words::quote(path).to_string()
    }

    fn wait_for_control(app: &mut Application, category: SessionConfigCategory) {
        for _ in 0..100 {
            app.poll_prompt_progress();
            if app
                .ui
                .session_config
                .controls
                .iter()
                .any(|control| control.category == category)
            {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    fn wait_for_image_prompt_capability(app: &mut Application) {
        for _ in 0..100 {
            app.poll_prompt_progress();
            if app.ui.prompt_capabilities.image && app.ui.prompt_capabilities.embedded_context {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    fn wait_for_available_commands(app: &mut Application) {
        for _ in 0..100 {
            app.poll_prompt_progress();
            if !app.ui.available_commands.is_empty() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    fn select_control(
        id: &str,
        label: &str,
        category: SessionConfigCategory,
        current: &str,
        choices: &[&str],
    ) -> SessionConfigControl {
        SessionConfigControl {
            id: id.into(),
            label: label.into(),
            description: None,
            category,
            source: SessionConfigSource::ConfigOption,
            current_value_id: current.into(),
            current_value_label: current.into(),
            choices: choices
                .iter()
                .map(|choice| SessionConfigChoice {
                    id: (*choice).into(),
                    label: (*choice).into(),
                    description: None,
                    provider: None,
                    provider_label: None,
                })
                .collect(),
            enabled: true,
        }
    }

    fn plan_entry(
        content: &str,
        priority: AgentPlanEntryPriority,
        status: AgentPlanEntryStatus,
    ) -> AgentPlanEntry {
        AgentPlanEntry {
            id: None,
            content: content.into(),
            priority,
            status,
        }
    }

    fn local_mode_control(current: &str) -> SessionConfigControl {
        let choices = [
            SessionConfigChoice {
                id: "plan".into(),
                label: "Plan".into(),
                description: None,
                provider: None,
                provider_label: None,
            },
            SessionConfigChoice {
                id: "build".into(),
                label: "Build".into(),
                description: None,
                provider: None,
                provider_label: None,
            },
        ];
        let current_value_label = choices
            .iter()
            .find(|choice| choice.id == current)
            .map(|choice| choice.label.clone())
            .unwrap_or_else(|| current.into());

        SessionConfigControl {
            id: "mode".into(),
            label: "Mode".into(),
            description: None,
            category: SessionConfigCategory::Mode,
            source: SessionConfigSource::LocalMode,
            current_value_id: current.into(),
            current_value_label,
            choices: choices.into_iter().collect(),
            enabled: true,
        }
    }

    #[test]
    fn reducer_applies_session_title_updated() {
        let dir = tempdir().unwrap();
        let mut ui = super::bootstrap::build_initial_ui(dir.path()).unwrap();
        assert_eq!(ui.session.title, "新 ACP 会话");

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::SessionTitleUpdated {
                title: "Fix authentication bug".into(),
            },
        );

        assert_eq!(ui.session.title, "Fix authentication bug");

        // Second update overwrites
        super::reducer::apply_event(
            &mut ui,
            ClientEvent::SessionTitleUpdated {
                title: "Refactor login flow".into(),
            },
        );

        assert_eq!(ui.session.title, "Refactor login flow");
    }

    #[test]
    fn reducer_hides_thought_text_and_tracks_thinking_activity() {
        let dir = tempdir().unwrap();
        let mut ui = super::bootstrap::build_initial_ui(dir.path()).unwrap();
        let initial_msg_count = ui.messages.len();

        super::reducer::apply_event(&mut ui, ClientEvent::ThinkingActivity { active: true });

        assert_eq!(ui.thinking_status, Some(ThinkingStatus::Active));
        assert!(
            ui.timeline
                .iter()
                .any(|item| matches!(item, TimelineItem::Thinking(_)))
        );
        assert_eq!(ui.messages.len(), initial_msg_count);

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::MessageChunk {
                role: MessageRole::Assistant,
                content: "Here is the answer.".into(),
            },
        );

        assert_eq!(ui.thinking_status, Some(ThinkingStatus::Completed));
        assert_eq!(ui.messages.len(), initial_msg_count + 1);
        assert!(!ui.messages[initial_msg_count].body.contains("thinking"));
    }

    #[test]
    fn reducer_tool_update_can_promote_existing_tool_to_subagent() {
        let dir = tempdir().unwrap();
        let mut ui = super::bootstrap::build_initial_ui(dir.path()).unwrap();

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolStarted {
                id: "task-1".into(),
                parent_id: None,
                name: "task".into(),
                kind: "tool".into(),
                summary: "task".into(),
                is_subagent: false,
                raw_input: Some("{}".into()),
            },
        );

        super::reducer::apply_event(
            &mut ui,
            ClientEvent::ToolUpdated {
                id: "task-1".into(),
                parent_id: Some("parent-1".into()),
                name: Some("task".into()),
                kind: Some("explore".into()),
                summary: Some("探索项目结构和状态".into()),
                is_subagent: true,
                raw_input: Some(
                    "{\"description\":\"探索项目结构和状态\",\"subagent_type\":\"explore\"}".into(),
                ),
                raw_output: None,
                terminal_output: None,
                is_partial: false,
            },
        );

        let tool = ui
            .tools
            .iter()
            .find(|tool| tool.call_id == "task-1")
            .expect("tool should exist");
        assert_eq!(tool.parent_call_id.as_deref(), Some("parent-1"));
        assert_eq!(tool.kind, "explore");
        assert!(tool.is_subagent);
    }
}
