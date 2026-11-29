# ACP Editor Architecture

## Goals

- Keep ACP protocol integration, application state, desktop transport, and frontend rendering in separate modules.
- Make the conversation view, tool-call timeline, repository review, and Monaco editor surface evolvable without rewriting the whole app.
- Keep Rust responsible for ACP, Git, persistence, and workflow orchestration while keeping frontend code focused on interaction and rendering.

## Stack Direction

- Backend and services: Rust
- Desktop shell and native bridge: Tauri v2
- Frontend workbench: React + TypeScript inside Tauri WebView
- Code editor and diff surface: Monaco Editor (`@monaco-editor/react`)

This architecture is implemented. The previous egui prototype has been replaced.

## Layering

### `crates/workspace-model`

Shared domain and presentation-facing data only.

- Session, message, tool, repository, diff, layout, and editor DTOs.
- Change-set DTOs for scoped file diffs: agent turn, agent conversation, manual edit, Git worktree, and tool preview sources.
- No ACP SDK code.
- No `git2` operations.
- No frontend framework or Monaco types.

### `crates/acp-core`

Transport and protocol mapping layer for agent backends, with ACP as the primary implementation.

- `events.rs`: stable internal `ClientEvent`/`SessionConfig` contract shared by ACP and direct backends.
- `client.rs`: session orchestration and worker boundary (`SessionHandle`/`PromptTask`).
- `runtime.rs`: ACP connection plus registered direct-backend dispatch (`HarnessBackend`, `CodexSessionBackend`).
- `mapping.rs`: converts ACP updates into internal messages, tool events, and patch proposals.
- `runtime/process/`: backend-neutral child-process, stdio line IO, SSH, and shutdown helpers.
- `runtime/permissions`: `PermissionBroker` and neutral shell-policy evaluation shared with direct Codex.

This crate owns transport edges and the stable event contract; UI knowledge stays out.

### `crates/codex-app-server-bridge`

Direct official Codex backend. Codex Core runs in the npm-installed `codex app-server --stdio` child process, not in the Kodex process.

- `process.rs`: owned local/SSH stdio process lifecycle and version gate; the local binary is resolved from the npm global prefix, remote from the Kodex npm prefix.
- `rpc.rs`: JSONL envelope dispatch, request correlation, server requests, timeouts, and overload retry.
- `session.rs`: initialize, thread/turn lifecycle, steering, cancellation, approvals, config, commands, titles, usage, and fork.
- `prompt.rs`: `UserPromptContent` → official `UserInput`, including workspace-safe references.
- `mapping.rs`: official thread/item/turn notifications → `ClientEvent`, with delta/completion reconciliation.

It depends on `acp-core` for the session/event/permission contracts and on the pinned `codex-app-server-protocol` for types. Raw app-server types do not reach app-core or the frontend. The backend is selected through structured `SessionConfig.codex_app_server` and remains behind the ACP-default `KODEX_CODEX_BACKEND` migration gate.

### `crates/app-core`

Application orchestration and state transitions.

- Owns canonical application state.
- Applies ACP events into internal state.
- Coordinates persistence, file open/save, patch apply/reject, repository refresh, and change-set lifecycle.
- Persists historical agent and manual edit diffs as scoped change sets with stored base/target snapshots.
- Exposes command-style entry points consumed by Tauri command handlers.

This is where operations such as `send_prompt`, `refresh_repository`, `open_editor_file`, `save_editor_file`, `apply_patch`, `stage_file`, `unstage_file`, and `commit` should live.

### `crates/git-service`

Repository inspection and mutation layer.

- Worktree status.
- Diff summaries.
- Stage, unstage, discard, and commit operations.

This crate should not know about frontend interaction patterns.

### `apps/desktop/src-tauri`

Desktop host and command/event bridge.

- Tauri bootstrap.
- Window lifecycle.
- Native menu and dialog integration.
- Command registration.
- Event emission from backend to frontend.

Recommended layout:

- `commands/session.rs`
- `commands/editor.rs`
- `commands/review.rs`
- `commands/git.rs`
- `events.rs`
- `state.rs`

This layer should be thin and delegate to app-core.

### `apps/desktop/ui`

Workbench presentation layer.

- Conversation timeline and composer.
- Tool call timeline and detail views.
- Review file tree and diff navigation.
- Monaco editor and Monaco diff editor integration.
- Desktop shell layout, app rail/sidebar state, thread header, selection state, and interaction flow.

This layer must not parse ACP schema types or implement Git logic directly.

## UI Responsibilities

### Conversation Surface

The center workspace should support a real session surface rather than a simple message list.

Recommended structure:

- `features/conversation/timeline`
- `features/conversation/composer`
- `features/conversation/context-bar`

Responsibilities:

- Render user and assistant messages.
- Render tool call summary rows inline with the session.
- Provide prompt input, mode switches, and session-level controls.

Thinking block (shared by every backend). Rationale text reaches the UI through
one path only: `ClientEvent::ThinkingActivity { active }` opens/closes the live
segment and `ClientEvent::ThinkingChunk { text }` streams it; the reducer folds
the text into a `TimelineItem::Thinking` block, and `ConversationTimeline`
renders the live block while `thinking_status == Active`. Each backend must feed
both events:

- **dsh**: `assistant-stream` reasoning deltas → `ThinkingChunk` (`mapping.rs`).
- **ACP agents** (codex-acp, claude-agent-acp, codebuddy): `agent_thought_chunk`
  → `ThinkingActivity` + `ThinkingChunk`. Dropping the chunk's text (only
  emitting the activity flag) renders a bare "思考中" pill with no reasoning,
  which is exactly how the codex thinking block went missing.
- **codex needs the *reasoning summary* channel**: `codex-acp` maps
  `ReasoningContentDelta` → `agent_thought_chunk`, but Codex only emits that
  event for `response.reasoning_summary_text.delta` (and the `done` variant)
  carrying a `summary_index`, inside an open `reasoning` output item — raw
  `reasoning_text` deltas are ignored. Two prerequisites decide whether the
  deltas exist upstream: the model catalog entry must not write
  `default_reasoning_summary: "none"` (Codex sends `reasoning.summary` only when
  this is not `none`; `supports_reasoning_summary_parameter` must be true), and
  the local Codex API proxy must translate a chat upstream's
  `choices[].delta.reasoning_content` into those standard Responses reasoning
  events instead of parking the text in the non-standard `reasoning_content`
  item field that Codex never reads.

### Tool Call Interaction

Tool calls are first-class entities.

Recommended structure:

- `features/tooling/timeline`
- `features/tooling/detail`
- `features/tooling/permissions`

Display rules:

- A tool call appears as a compact item in the conversation timeline.
- Selecting it opens detail in the right panel or bottom drawer.
- Diff-producing tool calls should deep-link into review and editor surfaces.

### Diff And Git Review

The right panel is a navigator and inspector, not the only diff renderer.

Recommended structure:

- `features/review/file-tree`
- `features/review/diff-outline`
- `features/review/actions`

The file list remains on the right. The selected diff should render in the center through Monaco diff mode where space is available.

### Companion Character

The workbench hosts an optional 3D companion character (yandere-style persona) as a self-contained floating layer.

Recommended structure:

- `features/companion/state` — pure state machine (`companionStateMachine`), session-event bridge (`companionBridge`), settings persistence (`companionSettingsStore`), React controller (`useCompanion`)
- `features/companion/persona` — three-tier intensity line corpus (`lines.ts`) and deduplicating picker (`pickLine.ts`)
- `features/companion/scene` — R3F Canvas wrapper (`CompanionCanvas`), VRM renderer (`CompanionAvatar`), procedural placeholder (`PlaceholderAvatar`), asset hook (`useVrmModel`)
- `features/companion/ui` — speech bubble and settings section

Key boundaries:

- Consumes only existing `UiSnapshot` / `UiSnapshotPatch` Tauri events (same source as `useWorkbenchSnapshot`); no new backend commands.
- Lazily loaded via `React.lazy` from `Workbench`; zero cost when disabled.
- Degrades gracefully: WebGL 3D → static portrait → bubble-only.

Diff identity is explicit. Review and timeline surfaces must open diffs by `change_set_id + path`, not by path alone. Persisted sources such as agent turns, overall agent conversation, and manual edits use the stored historical base/target text. Live Git sources use current repository tree pairs only: staged `HEAD -> index`, unstaged `index -> worktree`, and untracked `empty -> worktree`.

## Editing Design

The coding surface should be built around Monaco, with Rust controlling authoritative document and patch workflows.

### Backend Editor Responsibilities

Rust-side services should own:

- Open file resolution.
- File content loading and persistence.
- Dirty-state reconciliation checkpoints.
- Patch proposal lifecycle.
- Diff metadata and revalidation.
- Save conflict detection.

### Frontend Editor Responsibilities

Frontend Monaco integration should own:

- Editor instances.
- Text models.
- View state restore.
- Decorations.
- Diff editor setup.
- Split editor presentation.

Recommended frontend modules:

- `features/editor/editor-store`
- `features/editor/monaco-model-registry`
- `features/editor/monaco-decorations`
- `features/editor/monaco-diff`
- `features/editor/monaco-view-state`

### Editing Workflow

Suggested behavior:

1. Selecting a changed file in the right panel opens it in a center editor tab.
2. If ACP provided a patch, Monaco diff editor shows original versus proposed content.
3. User can switch between `Diff Preview` and `Editable File`.
4. Applying or rejecting a patch goes through Tauri commands into app-core.
5. Saving persists through Rust, then refreshes Git state and review counts.

That separation is required so conversation state, patch state, and file persistence do not drift apart.

## Data Flow

### Agent Backends To Frontend

- ACP runtime -> `acp-core` ACP mapping -> `ClientEvent`
- Codex `app-server --stdio` -> `codex-app-server-bridge` mapping -> `ClientEvent`
- dsh host RPC -> `dsh-bridge` mapping -> `ClientEvent`
- `acp-core`/`SessionHandle` -> app-core internal event
- app-core -> Tauri event payload
- frontend store -> conversation, tooling, review, and editor UI

### Frontend To Backend

- UI action -> Tauri invoke
- Tauri command -> app-core operation
- app-core -> ACP client, Codex app-server bridge, dsh bridge, git-service, or filesystem
- result -> DTO response and optional event broadcast

### Patch Review Flow

- ACP tool result -> normalized patch proposal in app-core
- frontend selects proposal -> request diff payload
- Monaco diff editor renders preview
- user accepts, rejects, or opens editable file
- Rust applies changes and refreshes repository state

### Change-Set Flow

- Agent file writes create an `AgentTurn` change set on the first verified modification in a turn.
- Completing a turn binds that change set to the assistant message so historical timeline changes can reopen later.
- `AgentConversation` is an aggregate derived from persisted agent turn change sets, not from current workspace files.
- Editor saves create `ManualEdit` change sets scoped to the active session and workspace.
- Git review remains a live, non-persisted source and never mutates session change history.

## Frontend Feature Boundaries

The next pass should move to feature folders instead of growing broad files.

- `apps/desktop/ui/src/features/conversation/*`
- `apps/desktop/ui/src/features/tooling/*`
- `apps/desktop/ui/src/features/review/*`
- `apps/desktop/ui/src/features/editor/*`
- `apps/desktop/ui/src/features/workbench/*`
- `apps/desktop/ui/src/features/session/*`
- `crates/app-core/src/commands/*`
- `crates/app-core/src/state/*`

This gives us clear ownership for:

- Prompt sending and session control.
- Tool detail selection and display.
- Editor tab state and Monaco integration.
- Workbench shell composition: app rail, contextual thread sidebar shell, compact global chrome, and thread header.
- Thread navigation presentation and client-side grouping.
- Review actions and Git flows.
- Backend command handlers with testable boundaries.

## Design Constraints

- Keep ACP schema types at the edge.
- Keep Tauri handlers thin.
- Keep Monaco-specific code out of generic state modules.
- Keep Git operations outside frontend code.
- Keep canonical session, review, and patch state in Rust services.
- Keep visual styling on the token layer: `apps/desktop/ui/src/theme.css` is the
  only place colours, radii, and the type scale are defined. Feature
  stylesheets consume tokens and never introduce hues. See
  [`docs/design-language.md`](/docs/design-language.md) for the system.

## Remote-Control Plane (Mobile)

A phone companion app can drive a running kodex over the public internet via a relay, without any inbound port on the PC. The PC dials the relay outbound; the phone dials the same relay; the relay routes frames between paired devices. All post-pairing traffic is end-to-end encrypted so the relay routes ciphertext only.

Three new crates form the plane:

- `crates/relay-protocol` — pure serde wire contract (`Envelope`, `ControlRequest`/`ControlResponse`, `EventFrame`, pairing/auth/binding/subscription messages, `EncryptedEnvelope`). No IO, no network, no crypto; vendored by the PC, the relay service, and the phone app.
- `crates/relay-client` — outbound-only relay client: device identity (X25519 + HMAC auth), scan-code pairing (one-time code + QR), E2E (ChaCha20-Poly1305 AEAD with HKDF-derived session key + `to_device_id` as AAD), and the connection module (WS dial, heartbeat, reconnect). Transport-only; depends on `relay-protocol` and `workspace-model`, not `app-core`.
- `app-core` `remote_control` — `RemoteControl` trait (session ops + `subscribe_updates`) taking/returning `workspace-model` DTOs only; `AppCoreRemoteControl` impl for tests, `DesktopRemoteControl` (in the Tauri shell) for the relay path.
- `apps/mobile` — the phone companion app (React Native + Expo + TypeScript). It vendors mirror types of `relay-protocol` and `workspace-model`, reimplements the byte-aligned crypto (`@noble/curves`/`@noble/hashes`/`@noble/ciphers`) and the receive-loop/driver pairing flow, and renders the same `UiSnapshot`/`UiSnapshotPatch` reducer output as the desktop frontend. See [`apps/mobile/README.md`](../apps/mobile/README.md) and the `add-mobile-companion-app` OpenSpec change.

Event delivery is unified: `Application` broadcasts lightweight `AppUpdate` signals (`UiUpdated`/`PermissionRequested`) via a `tokio::sync::broadcast` channel. Both the local frontend (`start_snapshot_bridge`, now signal-driven with a 220ms fallback) and the phone (via relay) subscribe to the same source, keep their own `UiPatchCursor`, and fetch Full/Patch deltas on each signal. There is no separate poll loop for the phone.

Remote-mode permission gating: prompts dispatched from a remote caller set `Application::remote_mode`, which suppresses full-access auto-approval of destructive permissions. The phone must send an explicit `ResolvePermission`; the tool is not executed until approval returns.

Relay projection (`app_core::project_remote_snapshot` / `project_remote_patch`, applied in the Tauri shell's `poll_active_and_get_remote_update`): the phone gets a bounded conversation surface — the last 200 timeline entries, only the messages/tools they reference (plus pending-permission tools), desktop-only fields zeroed, and `thinking_text` stripped (the phone renders the indicator, not the body). **Message bodies travel whole, newest first, within a 1 MiB budget**; only the older messages past it fall back to a 2 KiB head cap, and image bodies keep their own 16 KiB allowance so an attachment thumbnail never arrives truncated mid-base64. The order is load-bearing, not cosmetic: `message_deltas` is an append-only chain that the phone seeds from the snapshot body and validates against `base_len` — the length of the **unprojected** body. A flat per-message cap (the previous 2 KiB policy) silently cut the tail off every long reply *and* desynced that chain, because the phone's capped body could never equal the backend's base length: it rejected each append and resynced instead of streaming the rest, and a resync even replaced a fully streamed body with the capped prefix. Only bodies that no longer fit the budget are truncated, and those are the oldest messages, which never grow again.

Out of scope for this repo: the relay service itself (WS routing + account/subscription DB + payment). The phone companion app now lives in this repo at `apps/mobile` (it was previously out of scope); it consumes `relay-protocol`'s contract via vendored mirror types and byte-aligned crypto. Only the standalone relay service remains external.

## DeepSeek Harness Bridge (`crates/dsh-bridge`)

A parallel transport that speaks the DeepSeek Harness (dsh) host RPC instead of ACP, so Kodex can use dsh as a first-class agent with full UI fidelity (tool cards, plans, reasoning, diffs, usage) without modifying the dsh source. The dsh ACP bridge emits only committed text; the host RPC (`POST /api/<method>` for control, the `/api/remote.mux` WebSocket for events) carries the full `SessionEvent` log plus host-computed `ToolEventView` render intent, the same path the dsh browser shell uses.

- `crates/dsh-bridge` — HTTP + SSE client, lenient serde mirrors of the private dsh schema (`MuxFrame`/`HostFrame`/`SessionEvent`/`ToolEventView`), event mapping to `ClientEvent`, and the shared-host concurrency core (`HarnessHost` / `SessionRouter` / `HarnessHostRegistry`). Depends on `acp-core` (for `ClientEvent`/`SessionConfig`/`PermissionBroker`/`RuntimeCommand`); no raw dsh types leak to the frontend.
- `acp-core` dispatch — `runtime::run_session` checks `SessionConfig.harness_endpoint` first and delegates to a registered `HarnessBackend` trait object (inversion of control breaks the `acp-core` to `dsh-bridge` cycle: `acp-core` calls the bridge through a `OnceLock`-registered trait it does not name). Existing ACP paths are unchanged when `harness_endpoint` is absent.
- `SessionConfig.harness_endpoint` — `Option<String>`, `#[serde(skip)]` (transient, never persisted in ACP logs). Set by `app-core` settings when the harness backend is selected.

Shared-host model (Mode B): one `dsh web` process (or one external endpoint) serves multiple concurrent `SessionHandle`s. `HarnessHost` owns one mux WebSocket connection (the bridge opens one socket per logical stream), a dedicated multi-thread tokio runtime, and a `SessionRouter` (`DashMap<SessionId, SessionSink>`) that demuxes frames by `sessionId` to per-session event channels. Control POSTs go direct over the shared `reqwest` client (not serialized). Per-session isolation (event channel, command channel, `PermissionBroker`) is preserved at the `SessionHandle` boundary; sharing happens below it. The host runtime outlives any single session; the last session's exit tears down the host (closes the streams, disposes runtime, kills a Kodex-spawned process; never an external endpoint).

Event-plane contract per harness version — the Typert Remote framing is stable (`/api/remote.mux` WS; `{type:"open"|"cancel"}` up, `{type:"item"|"end"|"error"}` down), but the payloads moved between 0.1.2 and 0.1.5-rc.1, and the bridge must speak both:

- Live model output is **not** a durable event from 0.1.5 on. `assistant/chunk` is gone; text/reasoning arrive as `assistant-stream` frames on `session/follow`, which only a follower that opted in with `assistantStream: true` receives. Chunk frames carry an attempt id and only the `start` frame carries `turn`/`step` (the snapshot's `assistantStream.activeAttempt` covers attaching mid-attempt), and the frames are transient — they must never advance the re-baseline `seq` cursor. The finalized `assistant/message` re-emits no text for a step that already streamed, so a bridge that skips this channel shows neither the reply nor the reasoning.
- Every logical-stream value is wrapped in an `item` envelope, including the `$events` `ready` frame that carries the `clientId`. That envelope is also the bridge's answer-protocol probe: the same release moved `$events/result` behind the shared Connection RPC interceptor, so the request must be a full `client-request` (`{type,rpcId,method:"$events/result",payload:{args}}`) and the forwarded waterfall resolves with the **bare** answer value (`{answers}` for a question batch, the outcome string for an approval). A bare `{args}` body is refused with `gateway/bad-request: invalid client-request message` before the answer is looked at; the wrapped `{sessionId, answer}` value of 0.1.4 makes `ask_user_question` hand its tool a value it cannot read. Both shapes are selected by `AnswerProtocol` (detected from the ready envelope, corrected by one retry), and both an approval and a question are answered by their forwarded waterfall's `eventId`.
- Agent lifecycle facts arrive as host remote events (`api-session/status`, `api-session/error`). `api-session/status(<sessionId>, false)` is an agent running→idle transition that also happens at **every** normal turn end, so it only means "the session stopped" while a turn is still in flight (`turn/start` with no `turn/end`).
- Control-method **args names are descriptor-defined wire fields**, not the request object's field names: the gateway's `assertExactArguments` rejects any missing or extra key with `gateway/arguments-invalid` before the method runs. Endpoints whose single parameter is named `request` (`session/create`, `session/fork`, `session/page`, `session/prompt`, `session/cancel`, `session/selectModel`) must nest the body as `{ args: { request: … } }`; `session/list` uses `_request`; `session/modelCatalog` and `agentPresets/list` take an empty `{}`; `commands/execute` and `agentPresets/select` take their bare wire fields (the latter's Agent lookup is `agentId`, not `sessionId`). The source of truth is the `TYPERT_REMOTE.descriptors` table shipped inside the installed harness packages. A wrong shape fails the call while the caller may never see it — `session.cancel` is dispatched fire-and-forget from `cancel_prompt`, so a bare `{ sessionId }` args object made the desktop stop button do nothing at all (the turn kept streaming while the UI showed cancelled). The mock harness mirrors this exact-args check so tests catch it.

Stream reconnection: on stream end (socket close, or a logical `end`/`error` frame), the host reopens the stream and re-baselines every live session from its `last_seq` (`AtomicU64`) via `session.history`, bounded with `buffer_unordered(4)`; per-session history failures isolate (that session gets `Interrupted`), and a failed reopen fails all sessions. Approvals and questions bridge through the existing `PermissionBroker` plus `RuntimeCommand::ResolveHarnessApproval`, which POSTs the answer over whichever carrier the host speaks: dsh ≥ 0.1.5 forwards both as `$events` waterfalls (answered at `/api/$events/result`, correlated by the waterfall `eventId`, with the bare value the waterfall resolves to), while ≤ 0.1.4 took the wrapped `{sessionId, answer}` value on the same endpoint and answered approvals through `/api/respond` with a `client-response`; a late respond returns `not-pending` (treated as a no-op).

Degradation: per-tool stop is not supported (dsh exposes only whole-turn `session.cancel`); `StopTool` degrades to turn cancel with a UI note, and a rejected cancel is reported as a failed stop instead of a silent no-op. Non-loopback endpoints require a `trustedHosts` harness patch overlay (v1 targets loopback). The optional Kodex-managed `dsh web` spawn (`process.rs`) is scaffolded; v1 expects an explicit `harness_endpoint`. See the `add-dsh-bridge` OpenSpec change for the full design.

### Local MCP servers (web tools + image capability)

Kodex runs two loopback MCP servers — `kodex-web-tools` (the web-tools provider configured in Settings) and `kodex-image` (`view_image` / `generate_image` / `edit_image`, plus the prompt-level attachment degradation) — and hands them to agents two different ways:

- **ACP channels** (`codex-acp`, `kodex-claude`): the URL + token travel in `SessionConfig.mcp_servers` (`acp-core::http_mcp_server`).
- **DeepSeek Harness**: `dsh web` ignores ACP MCP config, so the servers are mounted as `@deepseek-ai/dsh-mcp-client` rows in Kodex's `--patch` overlay (`~/.kodex/dsh/kodex.patch.yml`, rendered by `dsh-bridge`'s `render_harness_patch`; the tools then appear as `mcp__kodex_web_tools__*` / `mcp__kodex_image__*`). The rows are written at bring-up, so the servers are started before `dsh web` spawns (`dsh_bringup::ensure_harness_endpoint`) and live exactly as long as that process.

Ownership (`app-core/src/shared_mcp.rs`): **one process per server for the whole app**, not one per session. Sessions hold *leases* — `WebToolsLease` / `ImageMcpLease` — which register a token on the shared server and unregister on drop. Everything session-specific lives behind that token: the web-tools provider client (so a settings change reaches the sessions started after it without disturbing running ones) and the image capability set + workspace root (so `tools/list` stays trimmed per model and generated images still land in that session's workspace). The image server's view cache is shared across sessions on purpose — the same picture is described once. The harness keeps one lease for its process (`HarnessExposedMcp`), since every dsh session shares the tools it mounted.

### Built-in browser and its right-panel view

The right panel's browser is not a picture of a browser: each panel tab is a native **child webview of the app window** (`apps/desktop/src-tauri/src/browser_panel/`, `Window::add_child`) — WebView2 on Windows, WKWebView on macOS — so rendering, scrolling, the input method and tab management are the platform's own. That is why both earlier designs are gone: the screencast one (`browser-service/src/view.rs`, `app-core/src/browser_view`, `commands/browser_view.rs`, `BrowserLiveView.tsx`), which made every keystroke wait for a frame, and the macOS floating-Chromium-window one (`macos.rs` / `macos_ax.rs`), which needed Accessibility permission to keep its windows above the app — so without it the panel opened a tab and showed nothing — and put a browser window on screen at launch. A browser exists only while a tab does.

On **Windows** the browser-use capability (`@playwright/mcp`) drives that very browser, because only WebView2 speaks CDP. The panel runs in its own profile (`~/.kodex/browser/panel`) started with `--remote-debugging-port`, and that port is the whole integration: the shell publishes the endpoint (`app_core::panel_browser::publish`, gated on a `probe` that the endpoint actually answers DevTools) and `BrowserFactory::acquire` gives a published panel endpoint priority over every choice in settings, so the provider is handed `--cdp-endpoint http://127.0.0.1:<panel port>` and drives the very page the user is looking at. A hidden WebView2 stops producing compositor frames, so the shell also publishes a native paint-lease factory (`browser-service/src/panel_paint.rs`): `BrowserMcpService` holds a refcounted lease for each provider call, the panel parks hidden pages visible off screen for that bounded period, then hides them again (with serialized native placement so an older hide cannot overwrite a newer lease); cancellation-safe `Lines::next_line` preserves partial frames across timeouts, and late lower-id responses are discarded instead of poisoning the next call. On macOS a WKWebView speaks no automation protocol at all, so the desktop shell instead publishes a `PanelDriver` (`browser-service/src/panel_driver.rs`, implemented by `browser_panel/driver.rs`), and the `kodex_browser` MCP server serves a static, provider-compatible tool catalog (`app-core/src/panel_browser_tools/`) whose calls drive the panel's webview directly — navigating its tabs and running an injected engine (`engine.js`: an aria-style snapshot with monotonic refs, plus synthetic input) inside the very page the user sees. No provider process, no Node and no Chromium is started for the tools on macOS. `browser-service` keeps `cdp.rs` (the CDP-over-WebSocket client the publish probe uses) and `managed.rs` (managed Chromium launch — the fallback wherever the provider path runs). Full design, event/command contracts and protocol notes: [`docs/browser-view-subsystem.md`](./browser-view-subsystem.md).
