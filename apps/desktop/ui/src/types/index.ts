export type SessionStatus =
  | "Idle"
  | "Streaming"
  | "WaitingForTool"
  | "Interrupted";
export type ToolStatus =
  | "Pending"
  | "Running"
  | "Succeeded"
  | "Failed"
  | "Interrupted";
export type PatchStatus = "Proposed" | "Applied" | "Staged" | "Discarded";
export type ChangeSection = "Staged" | "Unstaged" | "Untracked";
export type MessageRole = "User" | "Assistant" | "System";
export type InspectorTab = "Activity" | "Diff" | "Files" | "Sources";
export type SessionConfigCategory = "Model" | "Mode" | "ThoughtLevel" | "Other";
export type SessionConfigSource =
  | "ConfigOption"
  | "SessionModel"
  | "LegacyMode"
  | "LocalMode";

export type ThinkingSegment = { text: string };

/** `Thinking` as a bare string is the legacy unit-variant payload; the backend
 *  now carries each segment's text as `{ Thinking: ThinkingSegment }`. */
export type TimelineItem =
  | { Message: string }
  | { Tool: string }
  | "Thinking"
  | { Thinking: ThinkingSegment };

export type ThinkingStatus = "Active" | "Completed";

export type WorkspaceKind = "project" | "chats";

export interface WorkspaceDescriptor {
  id: string;
  name: string;
  root: string;
  location?: WorkspaceLocation;
  // Set by the backend for the project-less "聊天" workspace (`~/.kodex/chats`).
  // Optional so payloads from older builds keep deserializing.
  kind?: WorkspaceKind;
}

export type WorkspaceLocation =
  | { kind: "local" }
  | {
      kind: "remote_linux";
      profile_id?: string | null;
      ssh_target: string;
      ssh_port?: number | null;
      remote_path: string;
      agent_cli?: AgentCliId | null;
      agent_command?: string | null;
      local_port?: number | null;
      remote_port?: number | null;
    };

export interface RemoteLinuxWorkspace {
  profile_id?: string | null;
  ssh_target: string;
  ssh_port?: number | null;
  remote_path: string;
  ssh_password?: string | null;
  agent_cli?: AgentCliId | null;
  agent_command?: string | null;
  local_port?: number | null;
  remote_port?: number | null;
}

export interface RemoteMachineProfile {
  id: string;
  display_name: string;
  ssh_target: string;
  ssh_port?: number | null;
  created_at_ms: number;
  updated_at_ms: number;
  last_validation?: RemoteMachineValidation | null;
}

export interface RemoteMachineProfileInput {
  id?: string | null;
  display_name: string;
  ssh_target: string;
  ssh_port?: number | null;
}

export interface RemoteMachineProfilesSnapshot {
  profiles: RemoteMachineProfile[];
}

export type RemoteValidationPhaseKind =
  | "ssh"
  | "remote_path"
  | "agent_command"
  | "acp_ready";
export type RemoteValidationPhaseStatus = "succeeded" | "failed" | "skipped";

export interface RemoteMachineValidationPhase {
  phase: RemoteValidationPhaseKind;
  status: RemoteValidationPhaseStatus;
  elapsed_ms: number;
  message?: string | null;
}

export interface RemoteMachineValidation {
  ok: boolean;
  checked_at_ms: number;
  remote_path?: string | null;
  phases: RemoteMachineValidationPhase[];
}

export interface RemoteMachineValidationRequest {
  profile_id: string;
  remote_path?: string | null;
  ssh_password?: string | null;
  agent_cli?: AgentCliId | null;
  include_acp?: boolean;
}

export interface RemoteOpenRequest {
  request_id?: string | null;
  profile_id: string;
  remote_path: string;
  ssh_password?: string | null;
  agent_cli: AgentCliId;
}

export type RemoteOpenPhaseKind =
  | "ssh"
  | "platform"
  | "remote_path"
  | "runtime_directory"
  | "agent_install"
  | "agent_verify"
  | "acp_launch";
export type RemoteOpenPhaseStatus =
  | "running"
  | "succeeded"
  | "failed"
  | "skipped";

export interface RemoteOpenProgressEvent {
  request_id: string;
  phase: RemoteOpenPhaseKind;
  status: RemoteOpenPhaseStatus;
  elapsed_ms: number;
  message?: string | null;
}

export interface SessionSummary {
  id: string;
  workspace_id: string;
  title: string;
  model: string;
  mode: string | null;
  agent_cli: string | null;
  status: SessionStatus;
}

export interface SessionConfigChoice {
  id: string;
  label: string;
  description: string | null;
  provider: string | null;
  provider_label?: string | null;
}

export interface SessionConfigControl {
  id: string;
  label: string;
  description: string | null;
  category: SessionConfigCategory;
  source: SessionConfigSource;
  current_value_id: string;
  current_value_label: string;
  choices: SessionConfigChoice[];
  enabled: boolean;
}

export interface SessionConfigState {
  hydrated: boolean;
  controls: SessionConfigControl[];
}

export type AgentPlanEntryPriority = "high" | "medium" | "low";
export type AgentPlanEntryStatus =
  | "pending"
  | "in_progress"
  | "completed"
  | "cancelled";

export interface PromptInputCapabilities {
  image: boolean;
  embedded_context: boolean;
  session_steer: boolean;
}

export interface AvailableCommand {
  name: string;
  description: string;
  input_hint: string | null;
}

export type UserPromptContent =
  | { type: "text"; text: string }
  | {
      type: "image";
      data: string;
      mime_type: string;
      name: string | null;
      display_url?: string | null;
      thumbnail_data: string | null;
      thumbnail_mime_type: string | null;
    }
  | {
      type: "file";
      data?: string | null;
      text?: string | null;
      uri?: string | null;
      mime_type: string | null;
      name: string;
    }
  | {
      type: "workspace_file";
      path: string;
      start_line?: number | null;
      end_line?: number | null;
    };

/** What happened when a prompt was submitted: a new agent turn started, the
 *  content was steered into the running turn, or it was handled as a
 *  client-side command (e.g. the harness `/compact`) — no turn starts and the
 *  session stays Idle. */
export type PromptSendOutcome = "turn" | "steer" | "command";

export interface AgentPlanEntry {
  id?: string | null;
  content: string;
  priority: AgentPlanEntryPriority;
  status: AgentPlanEntryStatus;
}

export interface ChatMessage {
  id: string;
  role: MessageRole;
  body: string;
  created_at?: string;
  /** True for steer (追加指令) messages. Steers are not turn boundaries;
   * the timeline collapse logic skips flushTurn() for them. */
  is_steer?: boolean;
}

export interface ChatMessageDelta {
  id: string;
  append: string;
  /** UTF-16 code-unit length of the base body this delta extends (the
   *  backend patch-cursor body). The stream store is append-only and cannot
   *  recover from a desync by appending, so `useWorkbenchSnapshot` compares
   *  this against its local body length and re-syncs from a full snapshot on
   *  mismatch instead of appending a misaligned suffix. */
  base_len: number;
}

/**
 * A steer (追加指令) the user sent while a turn was already running.
 * Shown as a small pending area above the composer until the agent starts
 * responding to it, at which point the backend moves it into the timeline.
 */
export interface PendingSteer {
  message_id: string;
  body: string;
  created_at?: string;
}

export interface ToolLogEntry {
  title: string;
  body: string;
}

export interface TerminalOutput {
  exit_code: number | null;
  output: string;
}

/**
 * Transient upstream-retry state surfaced by the in-process codex_api_proxy
 * when an upstream provider returns a transient error (502 / 429 / transport
 * error). Pushed to the frontend via the `proxy:retry` event so the UI can
 * render a retry animation. `null` (event payload omitted) means no retry is
 * currently in flight — clear the animation.
 */
export interface ProxyRetryStatus {
  attempt: number;
  max_attempts: number;
  status_code: number | null;
  reason: string;
  active: boolean;
  provider: string | null;
}

export type TerminalSessionStatus = "running" | "exited";

export interface TerminalSession {
  terminal_id: string;
  workspace_root: string;
  cwd: string;
  shell: string;
  status: TerminalSessionStatus;
  exit_code: number | null;
  cols: number;
  rows: number;
}

/** Lifecycle of a capability's per-session resource. */
export type CapabilityResourceStatus =
  | "idle"
  | "active"
  | "closing"
  | "closed"
  | "failed";

/**
 * A persisted screenshot. Bytes live in attachment storage; the UI only ever
 * sees this handle, never the image itself.
 */
export interface ScreenshotHandle {
  path: string;
  width: number;
  height: number;
  byte_size: number;
  media_type: string;
}

export type BrowserMode = "launch" | "attach" | "persistent";

export interface BrowserSessionState {
  session_id: string;
  status: CapabilityResourceStatus;
  mode: BrowserMode;
  current_url: string;
  page_title: string;
  /** Downscaled base64 PNG for the panel, or null when none fits. */
  panel_rendition: string | null;
  latest_screenshot: ScreenshotHandle | null;
  version: number;
}

export interface ComputerSessionState {
  session_id: string;
  status: CapabilityResourceStatus;
  cursor_x: number | null;
  cursor_y: number | null;
  latest_screenshot: ScreenshotHandle | null;
  unavailable_facilities: string[];
  overlapping_sessions: string[];
  version: number;
}

/** A browser or computer-use state change pushed outside the snapshot poll. */
export type CapabilityStateEvent =
  | { kind: "browser"; state: BrowserSessionState }
  | { kind: "computer"; state: ComputerSessionState }
  | { kind: "browserClosed"; session_id: string }
  | { kind: "computerClosed"; session_id: string }
  | {
      kind: "unavailable";
      capability: string;
      detail: string;
      remedy: string;
    };

/** Why a session did not receive browser tools. */
export type WithheldReason =
  | "disabled"
  | "remote-workspace"
  | "unsupported-agent"
  | "unavailable";

export interface BrowserSettings {
  enabled: boolean;
  mode: BrowserMode;
  headless: boolean;
  executable_path: string;
  endpoint: string;
  allow_attach: boolean;
  /** Which Kodex-owned profile `persistent` mode uses. */
  profile_name: string;
  provider_version: string;
  tool_call_timeout_ms: number;
}

export interface BrowserPreflight {
  state:
    | { state: "ready" }
    | {
        state: "missing";
        detail: string;
        remedy: string;
        fix: PreflightFix;
      }
    | {
        state: "invalid";
        detail: string;
        remedy: string;
        fix: PreflightFix;
      };
  node_executable?: string;
  provider_version: string;
}

/** How a user resolves an unsatisfied prerequisite. */
export type PreflightFix = "install" | "configure";

export type BrowserInstallPhase =
  | { phase: "resolving" }
  | { phase: "installingPackage" }
  | { phase: "installingChromium" }
  | { phase: "verifying" }
  | { phase: "complete"; verified: boolean }
  | { phase: "failed"; step: string; detail: string };

export interface BrowserInstallState {
  phase: BrowserInstallPhase;
  label: string;
  running: boolean;
  verified: boolean;
  installed: boolean;
}

export interface TerminalOpenRequest {
  workspace_root?: string | null;
  force_new?: boolean;
  cols: number;
  rows: number;
}

export interface TerminalWriteRequest {
  terminal_id: string;
  data: string;
}

export interface TerminalResizeRequest {
  terminal_id: string;
  cols: number;
  rows: number;
}

export interface TerminalIdRequest {
  terminal_id: string;
}

export interface TerminalScrollback {
  terminal_id: string;
  data: string;
}

export interface TerminalOutputEvent {
  terminal_id: string;
  workspace_root: string;
  seq: number;
  data: string;
}

export interface TerminalStatusEvent {
  terminal_id: string;
  workspace_root: string;
  status: TerminalSessionStatus;
  cwd: string;
  shell: string;
  exit_code: number | null;
}

export interface TerminalExitEvent {
  terminal_id: string;
  workspace_root: string;
  exit_code: number | null;
}

/** One tab of the right panel's own browser — a native child webview of the app
 * window (WebView2 on Windows, WKWebView on macOS), not a page of the session's
 * headless Chromium.
 *
 * `tab_id` is the webview's label: the UI names a tab, the backend finds the
 * page. The browser itself is shared by the whole app, so tabs outlive a
 * session switch. See `docs/browser-view-subsystem.md`.
 */
export interface BrowserPanelTab {
  tab_id: string;
  url: string;
  title: string;
}

/** The panel's tabs, which one is showing, and the DevTools endpoint the
 *  agent's browser tools are pointed at (`null` whenever there is none to
 *  point them at — while the panel browser has not answered DevTools, and on
 *  macOS, where a WKWebView speaks no CDP at all and the tools keep the
 *  browser their settings name). */
export interface BrowserPanelState {
  tabs: BrowserPanelTab[];
  active: string | null;
  endpoint: string | null;
}

export interface BrowserPanelTabsEvent {
  tabs: BrowserPanelTab[];
  active: string | null;
}

/** A load starting or finishing in one panel tab. */
export interface BrowserPanelPageEvent {
  tab_id: string;
  url: string;
  event: "started" | "finished";
}

/** Where a panel tab ended up — a redirect, or a click inside the page. */
export interface BrowserPanelUrlEvent {
  tab_id: string;
  url: string;
}

/** A page in the panel asked for a new window. The panel is the browser, so the
 *  request becomes a new tab instead of a second window. */
export interface BrowserPanelNewWindowEvent {
  /** The tab the request came from, or the panel's spare page when it has no tab
   *  yet — the agent's first navigation arrives that way. */
  tab_id: string;
  url: string;
}

/** Which way through a page's history the panel's back/forward buttons go. */
export type BrowserPanelDirection = "back" | "forward";

export interface PermissionOption {
  id: string;
  label: string;
  kind: string;
}

export interface PermissionInputRequest {
  questions: PermissionInputQuestion[];
}

export interface PermissionInputQuestion {
  id: string;
  header: string;
  question: string;
  is_other: boolean;
  is_secret: boolean;
  multi_select: boolean;
  options: PermissionInputOption[];
}

export interface PermissionInputOption {
  label: string;
  description: string;
}

export interface PermissionInputResponse {
  answers: Record<string, string[]>;
}

export interface ToolDiffPreview {
  path: string;
  hunks: DiffHunk[];
}

export interface ToolInvocation {
  id: string;
  call_id: string;
  parent_call_id: string | null;
  name: string;
  kind: string;
  summary: string;
  status: ToolStatus;
  is_subagent: boolean;
  detail_text: string;
  logs: ToolLogEntry[];
  diff_paths: string[];
  diff_previews: ToolDiffPreview[];
  raw_input: string | null;
  raw_output: string | null;
  terminal_output: TerminalOutput | null;
  error: string | null;
  permission_options: PermissionOption[];
  permission_input: PermissionInputRequest | null;
  permission_decision: string | null;
  can_stop: boolean;
  stop_kind: string | null;
  stop_status: string | null;
  /** Screenshots a capture tool produced. Handles only — the card never
   *  receives image bytes. */
  screenshots?: ScreenshotHandle[];
}

export interface DiffStats {
  added: number;
  removed: number;
}

export interface DiffLine {
  kind: "Context" | "Added" | "Removed";
  content: string;
}

export interface DiffHunk {
  heading: string;
  lines: DiffLine[];
}

export interface ChangedFile {
  path: string;
  section: ChangeSection;
  stats: DiffStats;
  patch_status: PatchStatus;
  hunks: DiffHunk[];
}

export interface RepositorySnapshot {
  branch: string;
  head: string;
  changed_files: ChangedFile[];
  /** Local commits not yet on the upstream branch. */
  ahead_count?: number;
  /** Upstream commits not yet in the local branch. */
  behind_count?: number;
}

export interface SidebarSection {
  title: string;
  items: string[];
}

export type UsageEventScope =
  | "context_snapshot"
  | "turn_delta"
  | "session_total";
export type UsageSummaryGroupBy = "model" | "agent" | "workspace" | "session";

export interface UsageTokenBreakdown {
  input_tokens?: number | null;
  output_tokens?: number | null;
  cache_read_tokens?: number | null;
  cache_write_tokens?: number | null;
  reasoning_tokens?: number | null;
  total_tokens?: number | null;
  /** End-to-end request latency (ms). Only on timed TurnDelta events. */
  latency_ms?: number | null;
  /** Time-to-first-token (ms). Only on timed TurnDelta events. */
  ttft_ms?: number | null;
  /** Generation speed (output tokens/sec). Only on timed TurnDelta events. */
  tokens_per_second?: number | null;
}

export interface UsageContextSnapshot {
  used_tokens?: number | null;
  window_tokens?: number | null;
  updated_at?: string | null;
}

export interface UsageModelSummary {
  label: string;
  model?: string | null;
  provider?: string | null;
  agent_cli?: string | null;
  session_id?: string | null;
  workspace_root?: string | null;
  event_count: number;
  /** Token-reporting events only (TurnDelta + SessionTotal); excludes
   *  ContextSnapshot occupancy-only reports. */
  request_count: number;
  session_count: number;
  tokens: UsageTokenBreakdown;
  context_peak_tokens?: number | null;
  latest_at?: string | null;
  /** Average end-to-end latency (ms) over timed requests. */
  avg_latency_ms?: number | null;
  /** Average time-to-first-token (ms) over timed requests. */
  avg_ttft_ms?: number | null;
  /** Average generation speed (output tokens/sec) over timed requests. */
  avg_tokens_per_second?: number | null;
}

export interface SessionUsageSnapshot {
  context: UsageContextSnapshot;
  current_turn: UsageTokenBreakdown;
  session_total: UsageTokenBreakdown;
  by_model: UsageModelSummary[];
}

/** One calendar day's worth of usage for the daily chart (bucketed in the
 *  user's local timezone). `date` is `YYYY-MM-DD`.
 *  `tokens.total_tokens` is the sum of each per-model row's effective total;
 *  `by_model` holds the stackable per-model segments. */
export interface UsageDailyBucket {
  date: string;
  tokens: UsageTokenBreakdown;
  by_model: UsageModelSummary[];
}

export interface UsageSummaryRequest {
  workspace_root?: string | null;
  session_id?: string | null;
  from?: string | null;
  to?: string | null;
  all_workspaces?: boolean;
  include_archived?: boolean;
  group_by?: UsageSummaryGroupBy;
  /** UTC offset in minutes (JS `getTimezoneOffset()`: UTC − local, e.g.
   *  -480 for Asia/Shanghai). Drives local-timezone bucketing of the daily
   *  series chart; omitted/0 falls back to UTC. */
  utc_offset_minutes?: number | null;
}

export type UsageSummaryRow = UsageModelSummary;

export interface UiSnapshot {
  revision: number;
  workspace: WorkspaceDescriptor;
  workspace_connected?: boolean;
  session: SessionSummary;
  session_config: SessionConfigState;
  prompt_capabilities: PromptInputCapabilities;
  available_commands: AvailableCommand[];
  agent_plan: AgentPlanEntry[];
  messages: ChatMessage[];
  timeline: TimelineItem[];
  tools: ToolInvocation[];
  repository: RepositorySnapshot;
  inspector_tab: InspectorTab;
  inspector_sections: SidebarSection[];
  session_changes: SessionFileChange[];
  review_changes: SessionFileChange[];
  turn_changes: TurnFileChanges[];
  thinking_status: ThinkingStatus | null;
  thinking_text?: string;
  usage?: SessionUsageSnapshot;
  pending_steers?: PendingSteer[];
  history_total?: number;
  history_earliest_seq?: number | null;
}

export interface UiSnapshotPatch {
  revision: number;
  /** Revision this patch diffs FROM. Matches the locally accepted revision
   *  for a self-contained apply (coalesced revision jumps are normal); a
   *  mismatch means patch events were lost and the frontend must replay from
   *  the bridge's patch buffer. 0 = unknown (legacy emitters). */
  base_revision?: number;
  session: SessionSummary;
  session_config: SessionConfigState;
  prompt_capabilities: PromptInputCapabilities;
  available_commands: AvailableCommand[];
  agent_plan: AgentPlanEntry[];
  messages: ChatMessage[];
  message_deltas: ChatMessageDelta[];
  timeline_start: number;
  timeline: TimelineItem[];
  tools: ToolInvocation[];
  repository?: RepositorySnapshot | null;
  inspector_tab: InspectorTab;
  inspector_sections: SidebarSection[];
  session_changes: SessionFileChange[];
  review_changes: SessionFileChange[];
  turn_changes: TurnFileChanges[];
  thinking_status: ThinkingStatus | null;
  thinking_text?: string;
  usage?: SessionUsageSnapshot;
  pending_steers?: PendingSteer[];
}

export interface TurnFileChanges {
  message_id: string;
  changes: SessionFileChange[];
}

export interface RecentWorkspace {
  path: string;
  exists: boolean;
  remote?: RemoteLinuxWorkspace | null;
}

export interface SessionListItem {
  id: string;
  title: string;
  status: string;
  created_at: string;
  updated_at: string;
  message_count: number;
  acp_session_id?: string | null;
  agent_cli?: string | null;
  runtime_status?: "none" | "active" | "background_running" | "background_idle";
  attention_state?: "none" | "completed_unviewed" | "needs_attention";
}

export interface ArchivedSessionListItem {
  id: string;
  title: string;
  status: string;
  created_at: string;
  updated_at: string;
  archived_at: string;
  message_count: number;
  acp_session_id?: string | null;
  agent_cli?: string | null;
  workspace_root: string;
}

export interface OpenWorkspaceItem {
  workspace: WorkspaceDescriptor;
  active_session_id: string;
  session_count: number;
  is_active: boolean;
  connected: boolean;
}

export interface WorkspaceSessionList {
  workspace: WorkspaceDescriptor;
  sessions: SessionListItem[];
  active_session_id: string;
  is_active: boolean;
  connected: boolean;
}

// Automation (定时任务) types

export type AutomationScheduleKind = "once" | "interval" | "daily" | "weekly";

export interface AutomationSchedule {
  kind: AutomationScheduleKind;
  interval_minutes?: number | null;
  hour?: number | null;
  minute?: number | null;
  /** ISO weekday: 1 = Monday … 7 = Sunday. */
  weekday?: number | null;
  /** `once`: epoch milliseconds of the firing moment. */
  run_at_ms?: number | null;
}

export interface AutomationInput {
  name: string;
  prompt: string;
  workspace_root: string;
  /** Execution agent; defaults to the DeepSeek Harness. */
  agent_cli?: AgentCliId | null;
  /** dsh agent preset override (only meaningful for `deepseek-harness`). */
  agent_preset?: string | null;
  schedule: AutomationSchedule;
}

export type AutomationRunTrigger = "scheduled" | "manual";
export type AutomationRunStatus =
  | "running"
  | "completed"
  | "failed"
  | "interrupted";

export interface AutomationRunRecord {
  id: string;
  automation_id: string;
  trigger: AutomationRunTrigger;
  status: AutomationRunStatus;
  started_at: string;
  finished_at?: string | null;
  session_id?: string | null;
  workspace_root: string;
  error?: string | null;
}

export interface AutomationRecord {
  id: string;
  name: string;
  prompt: string;
  workspace_root: string;
  agent_cli?: AgentCliId | null;
  agent_preset?: string | null;
  schedule: AutomationSchedule;
  enabled: boolean;
  created_at: string;
  updated_at: string;
  next_run_at_ms?: number | null;
  run_count: number;
  last_run?: AutomationRunRecord | null;
}

/** Payload of the `automation:fired` event (the "到点提醒"). */
export interface AutomationFiredEvent {
  run_id: string;
  automation_id: string;
  name: string;
  workspace_root: string;
  session_id?: string | null;
  error?: string | null;
}

/** One dsh harness background job (后台任务) owned by a session — the wire
 *  `SessionJob` mirrored through `session_list_background_jobs`. */
export interface SessionJobRecord {
  id: string;
  kind: string;
  label: string;
  status: "running" | "stopping" | "completed" | "killed" | "failed" | (string & {});
  detail?: string | null;
  /** Epoch milliseconds. */
  startedAt: number;
  finishedAt?: number | null;
}

export type FileChangeType = "Created" | "Modified" | "Deleted";
export type ChangeSetSource =
  | "AgentTurn"
  | "AgentConversation"
  | "ManualEdit"
  | "GitWorktree"
  | "ToolPreview";
export type ChangeSetStatus =
  | "Pending"
  | "Complete"
  | "Live"
  | "LegacyIncomplete";
export type DiffQuality =
  | "Exact"
  | "LargeFileSkipped"
  | "BinarySkipped"
  | "MissingBaseline"
  | "FragmentRejected"
  | "LegacyIncomplete";

export interface ChangeSetSummary {
  id: string;
  source: ChangeSetSource;
  session_id: string | null;
  workspace_root: string;
  message_id: string | null;
  tool_call_id: string | null;
  owner_key: string | null;
  label: string;
  added_lines: number;
  removed_lines: number;
  file_count: number;
  updated_at: string;
  status: ChangeSetStatus;
}

export interface FileChangeSummary {
  change_set_id: string;
  path: string;
  change_type: FileChangeType;
  added_lines: number;
  removed_lines: number;
  quality: DiffQuality;
  updated_at: string;
}

export interface FileChangeRecord {
  change_set_id: string;
  path: string;
  change_type: FileChangeType;
  old_text: string | null;
  new_text: string | null;
  added_lines: number;
  removed_lines: number;
  quality: DiffQuality;
  updated_at: string;
}

export interface ListChangeSetsRequest {
  source?: ChangeSetSource | null;
  session_id?: string | null;
  workspace_root?: string | null;
}

export interface ListChangeSetFilesRequest {
  change_set_id: string;
}

export interface GetChangeSetFileDiffRequest {
  change_set_id: string;
  path: string;
}

export interface ChangeSetFilesResponse {
  change_set_id: string;
  files: FileChangeSummary[];
}

export interface SessionFileChange {
  path: string;
  change_type: FileChangeType;
  old_text: string | null;
  new_text: string;
  added_lines: number;
  removed_lines: number;
  timestamp: string;
}

export interface TabDescriptor {
  id: string;
  type: "conversation" | "changes" | "diff" | "editor";
  label: string;
  dirty?: boolean;
  ephemeral?: boolean;
  filePath?: string;
  diffSource?: "session" | "git" | "change-set";
  changeSetId?: string;
  diffChange?: SessionFileChange;
  /** Owning user/assistant message for turn diffs, used to lazy-load the
   *  stripped diff text via `session_get_turn_file_diff`. */
  diffMessageId?: string;
  diffRecord?: FileChangeRecord;
  lineNumber?: number;
  searchQuery?: string;
  /** Incrementing counter to force navigation even when lineNumber is the same */
  navToken?: number;
  /** Whether the user has interacted with this editor (scrolled, typed, etc.) */
  hasUserInteraction?: boolean;
}

export interface FileEntry {
  name: string;
  kind: "File" | "Directory";
  path: string;
}

export interface EditorFileVersion {
  content_hash: string;
  modified_ms: number | null;
  size: number;
}

export interface EditorFileSnapshot {
  path: string;
  content: string;
  version: EditorFileVersion;
  kind?: "text" | "image";
  mime_type?: string | null;
}

export interface LspServerStatus {
  languageId: string;
  configured: boolean;
  enabled: boolean;
  available: boolean;
  running: boolean;
  message: string | null;
}

export interface LspDiagnostic {
  path: string;
  message: string;
  severity: number;
  startLine: number;
  startCharacter: number;
  endLine: number;
  endCharacter: number;
}

// Search types

export interface SearchMatch {
  line_number: number;
  line_text: string;
}

export interface SearchFileResult {
  path: string;
  matches: SearchMatch[];
}

export interface SearchFileSuggestion {
  path: string;
  name: string;
}

export interface SearchNotice {
  message: string;
  url?: string | null;
  url_label?: string | null;
}

export interface SearchResult {
  query: string;
  file_suggestions: SearchFileSuggestion[];
  files: SearchFileResult[];
  total_matches: number;
  truncated: boolean;
  notice?: SearchNotice | null;
}

// App settings types

export type AgentCliId =
  | "codebuddy"
  | "goose"
  | "codex-acp"
  | "claude-agent-acp"
  | "deepseek-harness";
export type AppTheme =
  | "kodex_dark"
  | "midnight"
  | "graphite"
  | "forest"
  | "light";
export type CodexConnectionMode = "managed" | "default";
export type AgentProviderFamily = "codex" | "claude";
export type AgentProviderProxyKind =
  | "codex_default"
  | "responses"
  | "completion_to_responses"
  | "claude_native"
  | "completion_to_claude";
export type CustomProviderProtocol =
  | "chat_completions"
  | "responses"
  | "anthropic_messages";

export type ManagedProxyKind = "none" | "codebuddy";

export interface CustomProviderInput {
  providerId?: string | null;
  label: string;
  endpoint: string;
  protocol: CustomProviderProtocol;
  apiKey: string;
  modelListUrl?: string | null;
  port?: number | null;
}

export type ReasoningEffort =
  | "none"
  | "minimal"
  | "low"
  | "medium"
  | "high"
  | "xhigh";

export interface ModelCatalogEntry {
  slug: string;
  display_name?: string | null;
  context_window?: number | null;
  max_output_tokens?: number | null;
  supports_image_input?: boolean | null;
  reasoning_effort?: ReasoningEffort | null;
}

// Same shape as ModelCatalogEntry; kept as a distinct alias so command inputs
// and catalog reads remain decoupled at the type level.
export type ModelAttributesInput = ModelCatalogEntry;

export interface AgentProviderProfile {
  family: AgentProviderFamily;
  id: string;
  label: string;
  proxy_kind: AgentProviderProxyKind;
  selected: boolean;
  configured: boolean;
  base_url: string | null;
  managed_proxy_kind?: ManagedProxyKind;
  port?: number | null;
  hidden?: boolean;
  custom: boolean;
  protocol: CustomProviderProtocol | null;
  default_model: string | null;
  models: string[];
  // Rich per-model attributes mirrored from the backend. Old UI surfaces can
  // keep using `models`; new editor components should read `model_entries`.
  model_entries?: ModelCatalogEntry[];
  model_list_url: string | null;
  credential_label: string | null;
  requires_credential: boolean;
  help_text: string;
}

export interface AgentModelOption {
  id: string;
  label: string;
  provider_id: string;
  provider_label: string;
}

export interface AppSettings {
  selected_agent: AgentCliId;
  acp_port: number;
  theme: AppTheme;
  lsp_servers: Record<string, LspServerSettings>;
  codex_connection_mode: CodexConnectionMode;
  selected_codex_provider_profile_id: string | null;
  selected_claude_provider_profile_id: string | null;
  claude: ClaudeProviderSettings;
  web_tools: WebToolsSettings;
  browser?: BrowserSettings;
  dsh_default_preset?: string | null;
  /** Model that re-evaluates DSH session titles after each completed turn. Empty pair = inherit the current turn's route. */
  session_title?: SessionTitleSettings;
}

/**
 * Model that re-evaluates each DeepSeek Harness session's title after every
 * completed turn through Kodex's self-contained provider. The title changes
 * only when the conversation's primary task materially changes. The provider
 * otherwise inherits each turn's route, which can fail on models that cannot
 * answer inside the title budget and leave the previous/fallback title in
 * place.
 */
export interface SessionTitleSettings {
  provider: string;
  model: string;
}

export interface ClaudeProviderSettings {
  available_models: string[];
  fast_model: string | null;
}

export interface WebToolsSettings {
  enabled: boolean;
  provider: "brave" | "tavily" | string;
}

export interface LspServerSettings {
  enabled?: boolean | null;
  command?: string | null;
  args?: string[] | null;
}

export interface LspServerConfigInput {
  languageId: string;
  enabled: boolean;
  command: string;
  args: string[];
}

export interface LspProbeResult {
  available: boolean;
  resolvedPath: string | null;
  message: string | null;
}

export interface LspServerSettingsEntry {
  languageId: string;
  displayName: string;
  enabled: boolean;
  command: string;
  args: string[];
  defaultCommand: string;
  defaultArgs: string[];
  available: boolean;
  resolvedPath: string | null;
  running: boolean;
  message: string | null;
  customized: boolean;
}

export interface LspSettingsSnapshot {
  servers: LspServerSettingsEntry[];
}

export interface AgentCliStatus {
  id: AgentCliId;
  label: string;
  binary: string;
  installed: boolean;
  detected_path: string | null;
  selected: boolean;
  current_version?: string | null;
  latest_version?: string | null;
  error?: string | null;
}

export interface AgentSettingsSnapshot {
  settings: AppSettings;
  agents: AgentCliStatus[];
  env_override: string | null;
  codex_acp: CodexAcpSettingsStatus;
  claude: ClaudeProviderSettingsStatus;
  web_tools: WebToolsSettingsStatus;
  /** Browser preflight, resolved with the rest of the settings so the pane
   *  paints without a second round trip. */
  browser?: BrowserPreflight;
  image?: ImageSettingsStatus;
  commit_assistant?: CommitAssistantSettingsStatus;
  session_title?: SessionTitleSettingsStatus;
}

export interface SessionTitleSettingsStatus {
  provider: string;
  model: string;
  /** True when a resolvable provider+model pair is set. */
  configured: boolean;
}

export interface CommitAssistantSettingsStatus {
  provider: string;
  model: string;
  configured: boolean;
}

export interface CodexAcpSettingsStatus {
  provider: "default" | "byok" | "deepseek" | string;
  selected_profile_id: string;
  profiles: AgentProviderProfile[];
  connection_mode: CodexConnectionMode;
  deepseek_key_configured: boolean;
  config_path: string;
}

export interface ClaudeProviderSettingsStatus {
  selected_profile_id: string;
  profiles: AgentProviderProfile[];
  fast_model: string | null;
  fast_model_options: AgentModelOption[];
}

export interface WebToolsSettingsStatus {
  enabled: boolean;
  provider: "brave" | "tavily" | string;
  configured: boolean;
}

export type ImageGenerateProtocol =
  | "openai_images"
  | "chat_completions"
  | "gemini";

export interface ImageSettingsStatus {
  enabled: boolean;
  view_provider: string;
  view_model: string;
  view_configured: boolean;
  view_models: string[];
  generate_protocol: ImageGenerateProtocol;
  generate_model: string;
  generate_base_url: string;
  generate_default_size: string;
  /** 生图工具超时时间（秒）；缺省/0 按 300 秒处理。 */
  generate_timeout_seconds?: number | null;
  generate_configured: boolean;
}

export interface AgentInstallResult {
  agent: AgentCliId;
  success: boolean;
  message: string;
  manual_instruction: string | null;
  snapshot: AgentSettingsSnapshot;
}

// ── Skills (技能) ──

/** A skill entry from the remote repository. */
export interface RemoteSkill {
  name: string;
  path: string;
  description?: string | null;
}

/** A locally installed skill. */
export interface InstalledSkill {
  name: string;
  path: string;
  description?: string | null;
  is_system: boolean;
}

/** A skill entry from SkillHub search results. */
export interface SkillHubSkill {
  slug: string;
  name: string;
  summary: string;
  author: string;
  downloads?: number | null;
  score?: number | null;
  /** 上架时间（epoch 毫秒）——「最新」按它降序，卡片上也会显示。 */
  created_at?: number | null;
  namespace?: { handle?: string; display_name?: string } | null;
}
