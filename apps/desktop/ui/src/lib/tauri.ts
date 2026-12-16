import { invoke } from "@tauri-apps/api/core";
import type {
  UiSnapshot,
  UiSnapshotPatch,
  RepositorySnapshot,
  ChangedFile,
  RecentWorkspace,
  SessionFileChange,
  FileEntry,
  SessionConfigState,
  UserPromptContent,
  PromptSendOutcome,
  SearchResult,
  AgentCliId,
  AgentProviderFamily,
  AgentSettingsSnapshot,
  AgentInstallResult,
  OpenWorkspaceItem,
  WorkspaceSessionList,
  ArchivedSessionListItem,
  AppTheme,
  EditorFileSnapshot,
  EditorFileVersion,
  LspServerStatus,
  LspDiagnostic,
  LspSettingsSnapshot,
  LspServerConfigInput,
  LspProbeResult,
  ChangeSetSummary,
  ChangeSetFilesResponse,
  FileChangeRecord,
  ListChangeSetsRequest,
  ListChangeSetFilesRequest,
  GetChangeSetFileDiffRequest,
  TerminalOpenRequest,
  TerminalSession,
  TerminalWriteRequest,
  TerminalResizeRequest,
  TerminalIdRequest,
  TerminalScrollback,
  RemoteLinuxWorkspace,
  RemoteMachineProfileInput,
  RemoteMachineProfilesSnapshot,
  RemoteMachineValidationRequest,
  RemoteOpenRequest,
  PermissionInputResponse,
  UsageDailyBucket,
  UsageSummaryRequest,
  UsageSummaryRow,
  CustomProviderInput,
  ImageGenerateProtocol,
  ModelAttributesInput,
  AutomationInput,
  AutomationRecord,
  AutomationRunRecord,
  SessionJobRecord,
  RemoteSkill,
  InstalledSkill,
  SkillHubSkill,
  BrowserInstallState,
  BrowserPreflight,
  BrowserSettings,
  BrowserPanelDirection,
  BrowserPanelState,
  BrowserPanelTab,
} from "../types";

/**
 * Hand a URL to the operating system (the user's browser or mail handler).
 *
 * `source` names the caller so the backend log pins the exact click: web links
 * belong in the right-panel browser, so an external window is a decision that
 * should always be traceable.
 */
export async function openExternalUrl(url: string, source: string): Promise<void> {
  await invoke("open_external_url", { url, source });
}

export async function startupPerfMark(
  stage: string,
  detail?: string,
): Promise<void> {
  try {
    await invoke("startup_perf_mark", { stage, detail });
  } catch {
    // Startup diagnostics must never block the UI.
  }
}

export async function sessionGetState(): Promise<UiSnapshot> {
  return invoke<UiSnapshot>("session_get_state");
}

/** Lightweight revision probe: avoids cloning/serializing the whole snapshot
 *  on the periodic self-heal poll. The caller only falls back to
 *  `sessionGetState()` when the returned revision/session actually changed. */
export async function sessionGetRevision(): Promise<[string, number]> {
  return invoke<[string, number]>("session_get_revision");
}

/** Incremental self-heal: the emitted-patch chain continuing from
 *  `sinceRevision`, or `null` when the bridge's replay buffer cannot cover
 *  the span (caller falls back to a full `sessionGetState`). */
export async function sessionGetPatchesSince(
  sinceRevision: number,
): Promise<UiSnapshotPatch[] | null> {
  return invoke<UiSnapshotPatch[] | null>("session_get_patches_since", {
    sinceRevision,
  });
}

export async function sessionSendPrompt(
  prompt: UserPromptContent[],
): Promise<PromptSendOutcome> {
  return invoke("session_send_prompt", { prompt });
}

export async function sessionRetryUserMessage(
  messageId: string,
  text: string,
): Promise<void> {
  return invoke("session_retry_user_message", { messageId, text });
}

export async function sessionSetConfigControl(
  controlId: string,
  valueId: string,
  provider?: string | null,
): Promise<SessionConfigState> {
  return invoke<SessionConfigState>("session_set_config_control", {
    controlId,
    valueId,
    provider: provider ?? null,
  });
}

export async function sessionResolvePermission(
  requestId: string,
  optionId: string | null,
  guidance?: string | null,
  inputResponse?: PermissionInputResponse | null,
): Promise<void> {
  return invoke("session_resolve_permission", {
    requestId,
    optionId,
    guidance: guidance ?? null,
    inputResponse: inputResponse ?? null,
  });
}

export async function sessionCancel(): Promise<void> {
  return invoke("session_cancel");
}

export async function sessionStopTool(toolCallId: string): Promise<void> {
  return invoke("session_stop_tool", { toolCallId });
}

export async function gitStatus(): Promise<RepositorySnapshot> {
  return invoke<RepositorySnapshot>("git_status");
}

export async function gitRefresh(): Promise<RepositorySnapshot> {
  return invoke<RepositorySnapshot>("git_refresh");
}

export async function gitStage(paths: string[]): Promise<void> {
  return invoke("git_stage", { paths });
}

export async function gitUnstage(paths: string[]): Promise<void> {
  return invoke("git_unstage", { paths });
}

export async function gitCommit(message: string): Promise<void> {
  return invoke("git_commit", { message });
}

export async function gitPush(): Promise<string> {
  return invoke<string>("git_push");
}

/** Commit staged changes and immediately push to remote. */
export async function gitCommitAndPush(message: string): Promise<string> {
  return invoke<string>("git_commit_and_push", { message });
}

/** Ask a throwaway sub-agent (using the current model settings) to write a
 *  commit message for the currently staged changes. */
export async function gitGenerateCommitMessage(): Promise<string> {
  return invoke<string>("git_generate_commit_message");
}

export async function editorOpenFile(
  path: string,
): Promise<EditorFileSnapshot> {
  return invoke<EditorFileSnapshot>("editor_open_file", { path });
}

export async function editorSaveFile(
  path: string,
  content: string,
  baseVersion?: EditorFileVersion | null,
  overwrite = false,
): Promise<EditorFileSnapshot> {
  return invoke<EditorFileSnapshot>("editor_save_file", {
    path,
    content,
    baseVersion,
    overwrite,
  });
}

export async function editorGetContent(
  path: string,
): Promise<EditorFileSnapshot> {
  return invoke<EditorFileSnapshot>("editor_get_content", { path });
}

export async function editorLspOpenDocument(
  path: string,
  languageId: string,
  content: string,
): Promise<LspServerStatus> {
  return invoke<LspServerStatus>("editor_lsp_open_document", {
    path,
    languageId,
    content,
  });
}

export async function editorLspChangeDocument(
  path: string,
  languageId: string,
  content: string,
): Promise<number> {
  return invoke<number>("editor_lsp_change_document", {
    path,
    languageId,
    content,
  });
}

export async function editorLspSaveDocument(
  path: string,
  languageId: string,
  content: string,
): Promise<void> {
  return invoke("editor_lsp_save_document", { path, languageId, content });
}

export async function editorLspCloseDocument(
  path: string,
  languageId: string,
): Promise<void> {
  return invoke("editor_lsp_close_document", { path, languageId });
}

export async function editorLspGetDiagnostics(
  path: string,
  languageId: string,
): Promise<LspDiagnostic[]> {
  return invoke<LspDiagnostic[]>("editor_lsp_get_diagnostics", {
    path,
    languageId,
  });
}

export async function editorLspRequest<T = unknown>(
  languageId: string,
  method: string,
  params: Record<string, unknown>,
): Promise<T | null> {
  return invoke<T | null>("editor_lsp_request", { languageId, method, params });
}

export async function reviewGetDiff(path: string): Promise<ChangedFile | null> {
  return invoke<ChangedFile | null>("review_get_diff", { path });
}

export async function reviewGetGitDiffContent(
  path: string,
): Promise<SessionFileChange | null> {
  return invoke<SessionFileChange | null>("review_get_git_diff_content", {
    path,
  });
}

export async function reviewApplyPatch(path: string): Promise<void> {
  return invoke("review_apply_patch", { path });
}

export async function reviewRejectPatch(path: string): Promise<void> {
  return invoke("review_reject_patch", { path });
}

export async function workspaceOpen(
  path: string,
  agent?: AgentCliId,
  preset?: string | null,
): Promise<UiSnapshot> {
  return invoke<UiSnapshot>("workspace_open", { path, agent, preset: preset ?? null });
}

export async function workspaceOpenRemoteLinux(
  remote: RemoteLinuxWorkspace,
): Promise<UiSnapshot> {
  return invoke<UiSnapshot>("workspace_open_remote_linux", { remote });
}

export async function workspaceOpenRemoteProfile(
  request: RemoteOpenRequest,
): Promise<UiSnapshot> {
  return invoke<UiSnapshot>("workspace_open_remote_profile", { request });
}

export async function workspaceClose(): Promise<void> {
  return invoke("workspace_close");
}

export async function workspaceArchive(
  path: string,
): Promise<UiSnapshot | null> {
  return invoke<UiSnapshot | null>("workspace_archive", { path });
}

export async function workspaceListOpen(): Promise<OpenWorkspaceItem[]> {
  return invoke<OpenWorkspaceItem[]>("workspace_list_open");
}

export async function workspaceHasOpen(): Promise<boolean> {
  return invoke<boolean>("workspace_has_open");
}

export async function workspaceChatsRoot(): Promise<string> {
  return invoke<string>("workspace_chats_root");
}

export async function workspaceRestoreOpen(): Promise<UiSnapshot | null> {
  return invoke<UiSnapshot | null>("workspace_restore_open");
}

export async function workspaceSetActive(path: string): Promise<UiSnapshot> {
  return invoke<UiSnapshot>("workspace_set_active", { path });
}

export async function workspaceGetRecent(): Promise<RecentWorkspace[]> {
  return invoke<RecentWorkspace[]>("workspace_get_recent");
}

export async function workspaceRemoveRecent(path: string): Promise<void> {
  return invoke("workspace_remove_recent", { path });
}

export async function sessionList(): Promise<WorkspaceSessionList[]> {
  return invoke<WorkspaceSessionList[]>("session_list");
}

export async function sessionListArchived(): Promise<
  ArchivedSessionListItem[]
> {
  return invoke<ArchivedSessionListItem[]>("session_list_archived");
}

export async function sessionSwitch(
  id: string,
  workspaceRoot?: string,
): Promise<void> {
  return invoke("session_switch", { id, workspaceRoot });
}

export async function sessionCreate(
  workspaceRoot?: string,
  agent?: AgentCliId,
  preset?: string | null,
): Promise<void> {
  return invoke("session_create", { workspaceRoot, agent, preset: preset ?? null });
}

/** How a forked conversation branch is hosted. */
export type SessionForkMode = "workspace" | "worktree";

/** Result of forking a conversation from a message. The backend switches the
 *  active session (and, for worktree forks, the active workspace) before
 *  returning; the caller only needs to refresh its snapshot. */
export interface SessionForkOutcome {
  session_id: string;
  /** Workspace root the forked session lives in; differs from the source
   *  workspace only for worktree forks. */
  workspace_root: string | null;
  /** Created git branch name for worktree forks. */
  worktree_branch: string | null;
}

/** Fork a conversation from a completed assistant message. */
export async function sessionFork(
  messageId: string,
  mode: SessionForkMode,
): Promise<SessionForkOutcome> {
  return invoke<SessionForkOutcome>("session_fork", { messageId, mode });
}

/** One selectable fork branch point: a turn's opening user prompt plus its
 *  reply preview. Built from the session's FULL persisted history. */
export interface SessionForkCandidate {  turn_ordinal: number;
  user_message_id: string;
  user_excerpt: string;
  reply_excerpt: string;
}

/** List every fork branch point of the active session (all turns). */
export async function sessionForkCandidates(): Promise<SessionForkCandidate[]> {
  return invoke<SessionForkCandidate[]>("session_fork_candidates");
}

/** Rewrite the local handoff digest into a readable briefing with one model call
 *  (the provider configured for session titles). Rejects with a message the
 *  dialog shows while keeping the local digest. */
export async function sessionHandoffSummary(material: string): Promise<string> {
  return invoke<string>("session_handoff_summary", { material });
}

export async function sessionDelete(
  id: string,
  workspaceRoot?: string,
): Promise<void> {
  return invoke("session_delete", { id, workspaceRoot });
}

export async function sessionArchive(
  id: string,
  workspaceRoot?: string,
): Promise<void> {
  return invoke("session_archive", { id, workspaceRoot });
}

export async function sessionUnarchive(
  id: string,
  workspaceRoot?: string,
): Promise<void> {
  return invoke("session_unarchive", { id, workspaceRoot });
}

export async function sessionDeleteArchived(id: string): Promise<void> {
  return invoke("session_delete_archived", { id });
}

export async function sessionDeleteAllArchived(): Promise<void> {
  return invoke("session_delete_all_archived");
}

export async function sessionGetChanges(): Promise<SessionFileChange[]> {
  return invoke<SessionFileChange[]>("session_get_changes");
}

export async function usageGetSummary(
  request?: UsageSummaryRequest,
): Promise<UsageSummaryRow[]> {
  return invoke<UsageSummaryRow[]>("usage_get_summary", {
    request: request ?? null,
  });
}

/** P2: real daily usage series for the settings "每日用量" chart. */
export async function usageGetDailySeries(
  request?: UsageSummaryRequest,
): Promise<UsageDailyBucket[]> {
  return invoke<UsageDailyBucket[]>("usage_get_daily_series", {
    request: request ?? null,
  });
}

/** Count of token-reporting requests in the request's date range. Backs the
 *  settings "24H REQ" card; unlike `usageGetSummary` it does not fold in
 *  carry-over baseline events, so the count reflects only in-range requests. */
export async function usageGetRequestCount(
  request?: UsageSummaryRequest,
): Promise<number> {
  return invoke<number>("usage_get_request_count", {
    request: request ?? null,
  });
}

export async function sessionListChangeSets(
  request?: ListChangeSetsRequest,
): Promise<ChangeSetSummary[]> {
  return invoke<ChangeSetSummary[]>("session_list_change_sets", {
    request: request ?? null,
  });
}

export async function sessionListChangeSetFiles(
  request: ListChangeSetFilesRequest,
): Promise<ChangeSetFilesResponse> {
  return invoke<ChangeSetFilesResponse>("session_list_change_set_files", {
    request,
  });
}

export async function sessionGetChangeSetFileDiff(
  request: GetChangeSetFileDiffRequest,
): Promise<FileChangeRecord | null> {
  return invoke<FileChangeRecord | null>("session_get_change_set_file_diff", {
    request,
  });
}

export async function sessionGetFileDiff(
  path: string,
): Promise<SessionFileChange> {
  return invoke<SessionFileChange>("session_get_file_diff", { path });
}

export async function sessionGetTurnFileDiff(
  messageId: string,
  path: string,
): Promise<SessionFileChange> {
  return invoke<SessionFileChange>("session_get_turn_file_diff", {
    messageId,
    path,
  });
}

export interface HistoryPage {
  /** Session the page belongs to — stale pages from a pre-switch fetch must be
   *  dropped instead of merged into the visible session. */
  session_id: string;
  messages: UiSnapshot["messages"];
  tools: UiSnapshot["tools"];
  timeline: UiSnapshot["timeline"];
  earliest_seq: number | null;
  has_more: boolean;
}

export async function sessionLoadHistoryBefore(
  beforeSeq: number,
  limit: number,
): Promise<HistoryPage> {
  return invoke<HistoryPage>("session_load_history_before", {
    beforeSeq,
    limit,
  });
}

export async function sessionGetToolDetail(
  toolId: string,
): Promise<UiSnapshot["tools"][number]> {
  return invoke<UiSnapshot["tools"][number]>("session_get_tool_detail", {
    toolId,
  });
}

export async function fsListDir(path: string): Promise<FileEntry[]> {
  return invoke<FileEntry[]>("fs_list_dir", { path });
}

export async function fsRename(
  path: string,
  newName: string,
): Promise<FileEntry> {
  return invoke<FileEntry>("fs_rename", { path, newName });
}

export async function fsDeleteFile(path: string): Promise<void> {
  return invoke("fs_delete_file", { path });
}

export async function fsReveal(path: string, select = false): Promise<void> {
  return invoke("fs_reveal", { path, select });
}

export async function fsPathExists(paths: string[]): Promise<boolean[]> {
  return invoke<boolean[]>("fs_path_exists", { paths });
}

/** Grant the asset protocol read access to one local image file. */
export async function assetAllowImage(path: string): Promise<boolean> {
  return invoke<boolean>("asset_allow_image", { path });
}

export async function companionStageModel(sourcePath: string): Promise<string> {
  return invoke<string>("companion_stage_model", { sourcePath });
}

export async function fsFindByName(names: string[]): Promise<(string | null)[]> {
  return invoke<(string | null)[]>("fs_find_by_name", { names });
}

export async function fsMentionSuggest(query: string): Promise<FileEntry[]> {
  return invoke<FileEntry[]>("fs_mention_suggest", { query });
}

export async function sessionReconnect(): Promise<void> {
  return invoke("session_reconnect");
}

export async function fsSearch(query: string): Promise<SearchResult> {
  return invoke<SearchResult>("fs_search", { query });
}

export async function settingsGetAgentSnapshot(
  remoteProfileId?: string | null,
): Promise<AgentSettingsSnapshot> {
  return invoke<AgentSettingsSnapshot>("settings_get_agent_snapshot", {
    remoteProfileId: remoteProfileId ?? null,
  });
}

export async function settingsDetectAgents(
  remoteProfileId?: string | null,
): Promise<AgentSettingsSnapshot> {
  return invoke<AgentSettingsSnapshot>("settings_detect_agents", {
    remoteProfileId: remoteProfileId ?? null,
  });
}

export async function settingsSelectAgent(
  agent: AgentCliId,
  remoteProfileId?: string | null,
): Promise<AgentSettingsSnapshot> {
  return invoke<AgentSettingsSnapshot>("settings_select_agent", {
    agent,
    remoteProfileId: remoteProfileId ?? null,
  });
}

export async function settingsSelectTheme(
  theme: AppTheme,
  remoteProfileId?: string | null,
): Promise<AgentSettingsSnapshot> {
  return invoke<AgentSettingsSnapshot>("settings_select_theme", {
    theme,
    remoteProfileId: remoteProfileId ?? null,
  });
}

export async function settingsGetRemoteProfiles(): Promise<RemoteMachineProfilesSnapshot> {
  return invoke<RemoteMachineProfilesSnapshot>("settings_get_remote_profiles");
}

export async function settingsSaveRemoteProfile(
  input: RemoteMachineProfileInput,
): Promise<RemoteMachineProfilesSnapshot> {
  return invoke<RemoteMachineProfilesSnapshot>("settings_save_remote_profile", {
    input,
  });
}

export async function settingsDeleteRemoteProfile(
  profileId: string,
): Promise<RemoteMachineProfilesSnapshot> {
  return invoke<RemoteMachineProfilesSnapshot>(
    "settings_delete_remote_profile",
    { profileId },
  );
}

export async function settingsValidateRemoteProfile(
  request: RemoteMachineValidationRequest,
): Promise<RemoteMachineProfilesSnapshot> {
  return invoke<RemoteMachineProfilesSnapshot>(
    "settings_validate_remote_profile",
    { request },
  );
}

export async function settingsSaveWebToolsSettings(
  enabled: boolean,
  provider: string,
): Promise<AgentSettingsSnapshot> {
  return invoke<AgentSettingsSnapshot>("settings_save_web_tools_settings", {
    enabled,
    provider,
  });
}

export async function settingsSaveWebToolsProviderKey(
  provider: string,
  apiKey: string,
): Promise<AgentSettingsSnapshot> {
  return invoke<AgentSettingsSnapshot>("settings_save_web_tools_provider_key", {
    provider,
    apiKey,
  });
}

export async function settingsSaveImageViewSettings(
  enabled: boolean,
  provider: string,
  model: string,
): Promise<AgentSettingsSnapshot> {
  return invoke<AgentSettingsSnapshot>("settings_save_image_view_settings", {
    enabled,
    provider,
    model,
  });
}

export async function settingsSaveImageGenerateSettings(
  protocol: ImageGenerateProtocol,
  baseUrl: string,
  model: string,
  defaultSize: string,
  apiKeyEnv: string,
  timeoutSeconds: number,
): Promise<AgentSettingsSnapshot> {
  return invoke<AgentSettingsSnapshot>("settings_save_image_generate_settings", {
    protocol,
    baseUrl,
    model,
    defaultSize,
    apiKeyEnv,
    timeoutSeconds,
  });
}

export async function settingsSaveCommitAssistantSettings(
  provider: string,
  model: string,
): Promise<AgentSettingsSnapshot> {
  return invoke<AgentSettingsSnapshot>("settings_save_commit_assistant_settings", {
    provider,
    model,
  });
}

export async function settingsSaveSessionTitleSettings(
  provider: string,
  model: string,
): Promise<AgentSettingsSnapshot> {
  return invoke<AgentSettingsSnapshot>("settings_save_session_title_settings", {
    provider,
    model,
  });
}

export async function settingsSaveImageGenerateApiKey(
  apiKey: string,
): Promise<AgentSettingsSnapshot> {
  return invoke<AgentSettingsSnapshot>("settings_save_image_generate_api_key", {
    apiKey,
  });
}

export async function settingsSaveCodexAcpProviderKey(
  provider: string,
  apiKey: string,
  remoteProfileId?: string | null,
): Promise<AgentSettingsSnapshot> {
  return invoke<AgentSettingsSnapshot>("settings_save_codex_acp_provider_key", {
    provider,
    apiKey,
    remoteProfileId: remoteProfileId ?? null,
  });
}

export async function settingsSelectCodexAcpProvider(
  provider: string,
  remoteProfileId?: string | null,
): Promise<AgentSettingsSnapshot> {
  return invoke<AgentSettingsSnapshot>("settings_select_codex_acp_provider", {
    provider,
    remoteProfileId: remoteProfileId ?? null,
  });
}

export async function settingsSelectAgentProviderProfile(
  family: AgentProviderFamily,
  profileId: string,
  remoteProfileId?: string | null,
): Promise<AgentSettingsSnapshot> {
  return invoke<AgentSettingsSnapshot>(
    "settings_select_agent_provider_profile",
    { family, profileId, remoteProfileId: remoteProfileId ?? null },
  );
}

export async function settingsSaveAgentProviderSecret(
  family: AgentProviderFamily,
  profileId: string,
  secret: string,
  remoteProfileId?: string | null,
): Promise<AgentSettingsSnapshot> {
  return invoke<AgentSettingsSnapshot>("settings_save_agent_provider_secret", {
    family,
    profileId,
    secret,
    remoteProfileId: remoteProfileId ?? null,
  });
}

export async function settingsClearProviderConfiguration(
  provider: string,
  remoteProfileId?: string | null,
): Promise<AgentSettingsSnapshot> {
  return invoke<AgentSettingsSnapshot>(
    "settings_clear_provider_configuration",
    { provider, remoteProfileId: remoteProfileId ?? null },
  );
}
export async function settingsSaveCustomProvider(
  input: CustomProviderInput,
  remoteProfileId?: string | null,
): Promise<AgentSettingsSnapshot> {
  return invoke<AgentSettingsSnapshot>("settings_save_custom_provider", {
    input,
    remoteProfileId: remoteProfileId ?? null,
  });
}
export async function settingsRemoveCustomProvider(
  provider: string,
  remoteProfileId?: string | null,
): Promise<AgentSettingsSnapshot> {
  return invoke<AgentSettingsSnapshot>("settings_remove_custom_provider", {
    provider,
    remoteProfileId: remoteProfileId ?? null,
  });
}
export async function settingsSaveProviderModels(
  provider: string,
  models: ModelAttributesInput[],
  remoteProfileId?: string | null,
): Promise<AgentSettingsSnapshot> {
  return invoke<AgentSettingsSnapshot>("settings_save_provider_models", {
    provider,
    models,
    remoteProfileId: remoteProfileId ?? null,
  });
}

export async function settingsSyncProviderModelsFromUrl(
  provider: string,
  modelListUrl: string,
  remoteProfileId?: string | null,
): Promise<AgentSettingsSnapshot> {
  return invoke<AgentSettingsSnapshot>(
    "settings_sync_provider_models_from_url",
    {
      provider,
      modelListUrl,
      remoteProfileId: remoteProfileId ?? null,
    },
  );
}

export async function settingsResetProviderModels(
  provider: string,
  remoteProfileId?: string | null,
): Promise<AgentSettingsSnapshot> {
  return invoke<AgentSettingsSnapshot>("settings_reset_provider_models", {
    provider,
    remoteProfileId: remoteProfileId ?? null,
  });
}

export async function settingsSelectClaudeFastModel(
  modelId: string | null,
  remoteProfileId?: string | null,
): Promise<AgentSettingsSnapshot> {
  return invoke<AgentSettingsSnapshot>("settings_select_claude_fast_model", {
    modelId,
    remoteProfileId: remoteProfileId ?? null,
  });
}

export async function settingsInstallAgent(
  agent: AgentCliId,
): Promise<AgentInstallResult> {
  return invoke<AgentInstallResult>("settings_install_agent", { agent });
}

export interface DshVersionInfo {
  current_version: string | null;
  latest_version: string | null;
  update_available: boolean;
}

// There is deliberately no `settingsUpgradeDsh`: upgrading the global npm
// package while Maju runs would replace the files the `dsh web` host it spawned
// is executing from. The check above is read-only; the upgrade is the user's to
// run after quitting Maju (see the guidance in the dsh settings tab).
export async function settingsCheckDshUpdate(): Promise<DshVersionInfo> {
  return invoke<DshVersionInfo>("settings_check_dsh_update");
}

export interface DshPresetOption {
  id: string;
  label: string;
  description?: string | null;
}

export async function settingsListDshPresets(): Promise<DshPresetOption[]> {
  return invoke<DshPresetOption[]>("settings_list_dsh_presets");
}

export async function settingsSetDshPreset(
  preset: string | null,
): Promise<AgentSettingsSnapshot> {
  return invoke<AgentSettingsSnapshot>("settings_set_dsh_preset", { preset });
}

export async function settingsGetLspSnapshot(
  remoteProfileId?: string | null,
): Promise<LspSettingsSnapshot> {
  return invoke<LspSettingsSnapshot>("settings_get_lsp_snapshot", {
    remoteProfileId: remoteProfileId ?? null,
  });
}

export async function settingsSaveLspServer(
  config: LspServerConfigInput,
  remoteProfileId?: string | null,
): Promise<LspSettingsSnapshot> {
  return invoke<LspSettingsSnapshot>("settings_save_lsp_server", {
    config,
    remoteProfileId: remoteProfileId ?? null,
  });
}

export async function settingsResetLspServer(
  languageId: string,
  remoteProfileId?: string | null,
): Promise<LspSettingsSnapshot> {
  return invoke<LspSettingsSnapshot>("settings_reset_lsp_server", {
    languageId,
    remoteProfileId: remoteProfileId ?? null,
  });
}

export async function settingsProbeLspServer(
  command: string,
  remoteProfileId?: string | null,
): Promise<LspProbeResult> {
  return invoke<LspProbeResult>("settings_probe_lsp_server", {
    command,
    remoteProfileId: remoteProfileId ?? null,
  });
}

export async function terminalOpen(
  request: TerminalOpenRequest,
): Promise<TerminalSession> {
  return invoke<TerminalSession>("terminal_open", { request });
}

export async function terminalWrite(
  request: TerminalWriteRequest,
): Promise<void> {
  return invoke("terminal_write", { request });
}

export async function terminalScrollback(
  request: TerminalIdRequest,
): Promise<TerminalScrollback> {
  return invoke<TerminalScrollback>("terminal_scrollback", { request });
}

export async function terminalResize(
  request: TerminalResizeRequest,
): Promise<TerminalSession> {
  return invoke<TerminalSession>("terminal_resize", { request });
}

export async function terminalTerminate(
  request: TerminalIdRequest,
): Promise<void> {
  return invoke("terminal_terminate", { request });
}

export async function terminalRestart(
  request: TerminalResizeRequest,
): Promise<TerminalSession> {
  return invoke<TerminalSession>("terminal_restart", { request });
}

export async function terminalList(
  workspaceRoot?: string | null,
): Promise<TerminalSession[]> {
  return invoke<TerminalSession[]>("terminal_list", {
    workspaceRoot: workspaceRoot ?? null,
  });
}

/** Snapshot of the mobile remote-control plane surfaced to the UI. */
export interface RemoteControlStatus {
  enabled: boolean;
  connected: boolean;
  device_id?: string;
  pairing_qr?: string;
  /** Whether the shown pairing code has been registered with the relay. A
   * rendered QR the relay has never seen can never pair. */
  pairing_registered: boolean;
  /** Seconds until the shown pairing code expires (absent with no code). */
  pairing_expires_in_secs?: number;
  subscription_active?: boolean;
  bound: boolean;
  /** Email of the logged-in account, when a session is stored locally. */
  account_email?: string;
  /** Whether an account session (auth_token) is stored locally. */
  logged_in: boolean;
}

/** Kill switch: disable the relay-client (fail-open to disconnected). */
export async function remoteControlSetEnabled(enabled: boolean): Promise<void> {
  return invoke<void>("remote_control_set_enabled", { enabled });
}

/** Mint a fresh pairing QR payload (JSON string) for the phone to scan. */
export async function remoteControlPairingQr(): Promise<string | null> {
  return invoke<string | null>("remote_control_pairing_qr");
}

/** Current remote-control status for the UI status indicator. */
export async function remoteControlStatus(): Promise<RemoteControlStatus> {
  return invoke<RemoteControlStatus>("remote_control_status");
}

/** Step 1 of passwordless email-OTP login: ask the relay to email a code. */
export async function remoteControlSendLoginCode(email: string): Promise<void> {
  return invoke<void>("remote_control_send_login_code", { email });
}

/** Step 2: verify the emailed code; on success persists the account session. */
export async function remoteControlLogin(
  email: string,
  code: string,
): Promise<void> {
  return invoke<void>("remote_control_login", { email, code });
}

/** Forget the locally stored account session (logout). */
export async function remoteControlLogout(): Promise<void> {
  return invoke<void>("remote_control_logout");
}

// ── Automation (定时任务) ──

export async function automationList(): Promise<AutomationRecord[]> {
  return invoke<AutomationRecord[]>("automation_list");
}

export async function automationCreate(
  input: AutomationInput,
): Promise<AutomationRecord> {
  return invoke<AutomationRecord>("automation_create", { input });
}

export async function automationUpdate(
  id: string,
  input: AutomationInput,
): Promise<AutomationRecord> {
  return invoke<AutomationRecord>("automation_update", { id, input });
}

export async function automationDelete(id: string): Promise<void> {
  return invoke<void>("automation_delete", { id });
}

export async function automationSetEnabled(
  id: string,
  enabled: boolean,
): Promise<AutomationRecord> {
  return invoke<AutomationRecord>("automation_set_enabled", { id, enabled });
}

/** 立即运行: dispatch the automation's prompt right now as a manual run. */
export async function automationRunNow(id: string): Promise<AutomationRunRecord> {
  return invoke<AutomationRunRecord>("automation_run_now", { id });
}

export async function automationListRuns(
  id: string,
  limit?: number,
): Promise<AutomationRunRecord[]> {
  return invoke<AutomationRunRecord[]>("automation_list_runs", { id, limit });
}

// ── Skills (技能) ──

export async function skillsListRemote(
  repo?: string,
  path?: string,
): Promise<RemoteSkill[]> {
  return invoke<RemoteSkill[]>("skills_list_remote", { repo, path });
}

export async function skillsListInstalled(): Promise<InstalledSkill[]> {
  return invoke<InstalledSkill[]>("skills_list_installed");
}

export async function skillsInstall(
  repo: string,
  skillPath: string,
): Promise<InstalledSkill> {
  return invoke<InstalledSkill>("skills_install", { repo, skillPath });
}

export async function skillsUninstall(name: string): Promise<void> {
  return invoke<void>("skills_uninstall", { name });
}

export async function skillsGetDefaultDir(): Promise<string> {
  return invoke<string>("skills_get_default_dir");
}

export async function skillsGetDefaultRepo(): Promise<string> {
  return invoke<string>("skills_get_default_repo");
}

export async function skillsGetDefaultPath(): Promise<string> {
  return invoke<string>("skills_get_default_path");
}

// ── SkillHub ──

export async function skillhubStatus(): Promise<boolean> {
  return invoke<boolean>("skillhub_status");
}

export async function skillhubInstallCli(): Promise<string> {
  return invoke<string>("skillhub_install_cli");
}

export async function skillhubSearch(
  query: string,
): Promise<SkillHubSkill[]> {
  return invoke<SkillHubSkill[]>("skillhub_search", { query });
}

export async function skillhubRankings(
  rankingType: string,
): Promise<SkillHubSkill[]> {
  return invoke<SkillHubSkill[]>("skillhub_rankings", { rankingType });
}

/** Install a skill; resolves to the installed folder path. */
export async function skillhubInstall(slug: string): Promise<string> {
  return invoke<string>("skillhub_install", { slug });
}

/** Background jobs (后台任务) the dsh harness reports for the visible
 *  session (empty for non-harness agents). */
export async function sessionListBackgroundJobs(): Promise<SessionJobRecord[]> {
  return invoke<SessionJobRecord[]>("session_list_background_jobs");
}

/** Run browser preflight and return the result for the settings pane. */
export async function browserPreflight(): Promise<BrowserPreflight> {
  return invoke<BrowserPreflight>("browser_preflight");
}

/** Persist browser-use settings. Validation happens on the Rust side, so an
 *  unusable configuration is refused where the user made the change. */
export async function settingsSaveBrowserSettings(
  settings: BrowserSettings,
): Promise<AgentSettingsSnapshot> {
  return invoke<AgentSettingsSnapshot>("settings_save_browser_settings", { settings });
}

/** Re-run browser preflight without saving. */
export async function settingsBrowserPreflight(): Promise<BrowserPreflight> {
  return invoke<BrowserPreflight>("settings_browser_preflight");
}

/** Install the pinned browser provider, or join an install already running. */
export async function browserInstall(): Promise<BrowserInstallState> {
  return invoke<BrowserInstallState>("browser_install");
}

/** Read install progress without starting anything. */
export async function browserInstallState(): Promise<BrowserInstallState> {
  return invoke<BrowserInstallState>("browser_install_state");
}

/** Re-run browser preflight, so a finished install clears the warning
 *  without reopening settings. */
export async function browserRefreshPreflight(): Promise<BrowserPreflight> {
  return invoke<BrowserPreflight>("browser_refresh_preflight");
}

/* The right panel's own browser (docs/browser-view-subsystem.md): a native
 * WebView2 webview per tab, in the app window, in its own profile. Rendering,
 * scrolling and the input method are the platform's own, and the agent drives
 * the very same browser through the DevTools endpoint reported here. */

/** The panel's tabs, the active one, and the agent's endpoint for this run. */
export async function browserPanelState(): Promise<BrowserPanelState> {
  return invoke<BrowserPanelState>("browser_panel_state");
}

/** Open a URL as a new panel tab. */
export async function browserPanelOpen(url: string): Promise<BrowserPanelTab> {
  return invoke<BrowserPanelTab>("browser_panel_open", { url });
}

export async function browserPanelClose(tabId: string): Promise<void> {
  return invoke<void>("browser_panel_close", { tabId });
}

/** Show one tab (and the browser with it), hiding the others. */
export async function browserPanelActivate(tabId: string): Promise<void> {
  return invoke<void>("browser_panel_activate", { tabId });
}

/** Hide the browser without closing anything: the panel is on another tab, and
 *  a native webview paints above the app's own UI. */
export async function browserPanelHide(): Promise<void> {
  return invoke<void>("browser_panel_hide");
}

export async function browserPanelNavigate(
  tabId: string,
  url: string,
): Promise<void> {
  return invoke<void>("browser_panel_navigate", { tabId, url });
}

export async function browserPanelReload(tabId: string): Promise<void> {
  return invoke<void>("browser_panel_reload", { tabId });
}

export async function browserPanelHistory(
  tabId: string,
  direction: BrowserPanelDirection,
): Promise<void> {
  return invoke<void>("browser_panel_history", { tabId, direction });
}

/** Where the panel's slot is on screen, in logical pixels — the hole in the
 *  app's UI the native webview is moved onto. */
export async function browserPanelBounds(
  x: number,
  y: number,
  width: number,
  height: number,
): Promise<void> {
  return invoke<void>("browser_panel_bounds", { x, y, width, height });
}
