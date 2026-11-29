#!/usr/bin/env node

/**
 * Offline, real-binary probe for the pinned Codex app-server protocol.
 *
 * Usage:
 *   node scripts/codex-app-server/probe-codex-app-server.mjs --binary C:\path\to\codex.exe
 *
 * No turn is started. The child receives an isolated CODEX_HOME/HOME and a
 * loopback-only model provider backed by a static model catalog. All durable
 * fixtures and threads live below the temporary root and are removed on exit.
 */

import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import {
  mkdirSync,
  mkdtempSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";
import process from "node:process";
import { setTimeout as delay } from "node:timers/promises";

const REQUEST_TIMEOUT_MS = 20_000;
const SHUTDOWN_TIMEOUT_MS = 3_000;
const MODEL = "kodex-probe-model";
const PROVIDER = "kodex_probe";
const DEVELOPER_MARKER = `KODEX_APP_SERVER_PROBE:${randomUUID()}`;
const ALLOWED_METHODS = new Set([
  "initialize",
  "initialized",
  "thread/start",
  "thread/read",
  "thread/list",
  "thread/resume",
  "model/list",
  "thread/settings/update",
  "thread/fork",
  "account/read",
]);

class RpcError extends Error {
  constructor(error) {
    super(error?.message ?? "unknown JSON-RPC error");
    this.name = "RpcError";
    this.code = error?.code;
    this.data = error?.data;
  }
}

class SkipCheck extends Error {
  constructor(message) {
    super(message);
    this.name = "SkipCheck";
  }
}

class CodexAppServer {
  constructor(binary, workspace, env) {
    this.child = spawn(binary, ["app-server", "--stdio"], {
      cwd: workspace,
      env,
      windowsHide: true,
      stdio: ["pipe", "pipe", "pipe"],
    });
    this.nextId = 1;
    this.pending = new Map();
    this.notificationWaiters = new Set();
    this.notifications = [];
    this.serverRequests = [];
    this.wire = [];
    this.stdoutBuffer = "";
    this.stderr = "";
    this.closed = false;
    this.closeInfo = null;
    this.writeChain = Promise.resolve();

    this.closePromise = new Promise((resolve) => {
      this.child.once("close", (code, signal) => {
        this.closed = true;
        this.closeInfo = { code, signal };
        const error = new Error(
          `codex app-server closed (code=${code}, signal=${signal}); ${this.stderrTail()}`,
        );
        for (const waiter of this.pending.values()) {
          clearTimeout(waiter.timeout);
          waiter.reject(error);
        }
        this.pending.clear();
        for (const waiter of this.notificationWaiters) {
          clearTimeout(waiter.timeout);
          waiter.reject(error);
        }
        this.notificationWaiters.clear();
        resolve(this.closeInfo);
      });
    });
    this.child.once("error", (error) => {
      this.closed = true;
      for (const waiter of this.pending.values()) {
        clearTimeout(waiter.timeout);
        waiter.reject(error);
      }
      this.pending.clear();
    });
    this.child.stdout.setEncoding("utf8");
    this.child.stdout.on("data", (chunk) => this.onStdout(chunk));
    this.child.stderr.setEncoding("utf8");
    this.child.stderr.on("data", (chunk) => {
      this.stderr = `${this.stderr}${chunk}`.slice(-65_536);
    });
  }

  onStdout(chunk) {
    this.stdoutBuffer += chunk;
    while (true) {
      const newline = this.stdoutBuffer.indexOf("\n");
      if (newline < 0) break;
      const line = this.stdoutBuffer.slice(0, newline).replace(/\r$/, "");
      this.stdoutBuffer = this.stdoutBuffer.slice(newline + 1);
      if (!line.trim()) continue;
      let message;
      try {
        message = JSON.parse(line);
      } catch (error) {
        this.abortPending(new Error(`invalid app-server JSONL: ${error.message}`));
        continue;
      }
      this.onMessage(message);
    }
  }

  onMessage(message) {
    if (!message || typeof message !== "object" || Array.isArray(message)) return;
    const hasMethod = typeof message.method === "string";
    const hasId = Object.hasOwn(message, "id");
    if (hasId && !hasMethod && (Object.hasOwn(message, "result") || Object.hasOwn(message, "error"))) {
      const key = idKey(message.id);
      const waiter = this.pending.get(key);
      if (!waiter) return;
      this.pending.delete(key);
      clearTimeout(waiter.timeout);
      this.wire.push({ direction: "in", kind: "response", id: message.id, method: waiter.method });
      if (Object.hasOwn(message, "error")) waiter.reject(new RpcError(message.error));
      else waiter.resolve(message.result);
      return;
    }
    if (hasMethod && hasId) {
      this.serverRequests.push({ id: message.id, method: message.method });
      this.wire.push({ direction: "in", kind: "serverRequest", id: message.id, method: message.method });
      // This probe expects no approvals. Still answer unknown server requests so
      // the connection is genuinely bidirectional and cannot deadlock a caller.
      void this.send({
        id: message.id,
        error: { code: -32601, message: `Probe does not handle ${message.method}` },
      });
      return;
    }
    if (hasMethod) {
      this.notifications.push(message);
      this.wire.push({ direction: "in", kind: "notification", method: message.method });
      for (const waiter of [...this.notificationWaiters]) {
        let matches = false;
        try {
          matches = waiter.method === message.method && waiter.predicate(message.params);
        } catch {
          matches = false;
        }
        if (!matches) continue;
        this.notificationWaiters.delete(waiter);
        clearTimeout(waiter.timeout);
        waiter.resolve(message.params);
      }
    }
  }

  async send(message) {
    if (this.closed || this.child.stdin.destroyed) {
      throw new Error(`cannot write to closed app-server; ${this.stderrTail()}`);
    }
    this.writeChain = this.writeChain.then(
      () =>
        new Promise((resolve, reject) => {
          this.child.stdin.write(`${JSON.stringify(message)}\n`, "utf8", (error) => {
            if (error) reject(error);
            else resolve();
          });
        }),
    );
    return this.writeChain;
  }

  async request(method, params = undefined, timeoutMs = REQUEST_TIMEOUT_MS) {
    if (!ALLOWED_METHODS.has(method)) {
      throw new Error(`probe attempted a forbidden model/turn or unapproved method: ${method}`);
    }
    if (this.closed) throw new Error(`app-server is closed; ${this.stderrTail()}`);
    const id = this.nextId++;
    const key = idKey(id);
    const response = new Promise((resolve, reject) => {
      const timeout = setTimeout(() => {
        this.pending.delete(key);
        reject(new Error(`${method} timed out after ${timeoutMs}ms; ${this.stderrTail()}`));
      }, timeoutMs);
      this.pending.set(key, { resolve, reject, timeout, method });
    });
    this.wire.push({ direction: "out", kind: "request", id, method });
    try {
      await this.send(params === undefined ? { id, method } : { id, method, params });
    } catch (error) {
      const waiter = this.pending.get(key);
      if (waiter) clearTimeout(waiter.timeout);
      this.pending.delete(key);
      throw error;
    }
    return response;
  }

  async notify(method, params = undefined) {
    if (!ALLOWED_METHODS.has(method)) {
      throw new Error(`probe attempted a forbidden model/turn or unapproved method: ${method}`);
    }
    this.wire.push({ direction: "out", kind: "notification", method });
    await this.send(params === undefined ? { method } : { method, params });
  }

  waitForNotification(method, predicate = () => true, timeoutMs = REQUEST_TIMEOUT_MS) {
    for (const notification of this.notifications) {
      if (notification.method === method && predicate(notification.params)) {
        return Promise.resolve(notification.params);
      }
    }
    return new Promise((resolve, reject) => {
      const waiter = { method, predicate, resolve, reject, timeout: null };
      waiter.timeout = setTimeout(() => {
        this.notificationWaiters.delete(waiter);
        reject(new Error(`timed out waiting for ${method}; ${this.stderrTail()}`));
      }, timeoutMs);
      this.notificationWaiters.add(waiter);
    });
  }

  abortPending(error) {
    for (const waiter of this.pending.values()) {
      clearTimeout(waiter.timeout);
      waiter.reject(error);
    }
    this.pending.clear();
  }

  stderrTail() {
    return this.stderr.trim() ? `stderr: ${this.stderr.trim().slice(-4_000)}` : "stderr: <empty>";
  }

  async stop() {
    if (!this.closed) {
      this.abortPending(new Error("probe shutdown"));
      this.child.stdin.end();
      let stopped = await Promise.race([
        this.closePromise.then(() => true),
        delay(SHUTDOWN_TIMEOUT_MS).then(() => false),
      ]);
      if (!stopped) {
        this.child.kill();
        stopped = await Promise.race([
          this.closePromise.then(() => true),
          delay(SHUTDOWN_TIMEOUT_MS).then(() => false),
        ]);
      }
      if (!stopped) throw new Error("codex app-server did not exit after stdin close and kill");
    }
    await this.closePromise;
    return this.closeInfo;
  }
}

function idKey(id) {
  if (typeof id !== "string" && typeof id !== "number") {
    throw new Error(`unsupported JSON-RPC id: ${JSON.stringify(id)}`);
  }
  return `${typeof id}:${String(id)}`;
}

function parseArgs(argv) {
  const parsed = { binary: null, help: false };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--help" || arg === "-h") parsed.help = true;
    else if (arg === "--binary") {
      parsed.binary = argv[++index];
      if (!parsed.binary) throw new Error("--binary requires a path");
    } else if (arg.startsWith("--binary=")) parsed.binary = arg.slice("--binary=".length);
    else throw new Error(`unknown argument: ${arg}`);
  }
  if (!parsed.help && !parsed.binary) throw new Error("--binary is required");
  return parsed;
}

function createStaticCatalog() {
  return {
    models: [
      {
        slug: MODEL,
        display_name: "Kodex Offline Probe Model",
        description: "Static metadata only; never contacted by this probe.",
        default_reasoning_level: "low",
        supported_reasoning_levels: [
          { effort: "low", description: "Probe low effort" },
          { effort: "medium", description: "Probe medium effort" },
        ],
        shell_type: "shell_command",
        visibility: "list",
        supported_in_api: true,
        priority: 1,
        availability_nux: null,
        upgrade: null,
        base_instructions: "Kodex app-server offline probe base instructions.",
        support_verbosity: false,
        default_verbosity: null,
        apply_patch_tool_type: null,
        truncation_policy: { mode: "tokens", limit: 16_000 },
        supports_parallel_tool_calls: false,
        experimental_supported_tools: [],
      },
    ],
  };
}

function createUnknownRollout(codexHome, workspace) {
  const id = randomUUID();
  const timestamp = "2025-01-05T12:00:00Z";
  const filenameTimestamp = "2025-01-05T12-00-00";
  const directory = path.join(codexHome, "sessions", "2025", "01", "05");
  mkdirSync(directory, { recursive: true });
  const rolloutPath = path.join(directory, `rollout-${filenameTimestamp}-${id}.jsonl`);
  const preview = "Kodex legacy Unknown-source list fixture";
  const lines = [
    {
      timestamp,
      type: "session_meta",
      payload: {
        session_id: id,
        id,
        timestamp,
        cwd: workspace,
        originator: "kodex_app_server_probe",
        cli_version: "0.146.0",
        source: "unknown",
        model_provider: PROVIDER,
        base_instructions: null,
        selected_capability_roots: [],
        history_mode: "legacy",
      },
    },
    {
      timestamp,
      type: "response_item",
      payload: {
        type: "message",
        role: "user",
        content: [{ type: "input_text", text: preview }],
      },
    },
    {
      timestamp,
      type: "event_msg",
      payload: { type: "user_message", message: preview, kind: "plain" },
    },
  ];
  writeFileSync(rolloutPath, `${lines.map((line) => JSON.stringify(line)).join("\n")}\n`, "utf8");
  return { id, rolloutPath };
}

function createIsolatedEnv(tempRoot, codexHome, transientDirs) {
  const env = { ...process.env };
  for (const key of Object.keys(env)) {
    if (
      /^(?:CODEX_|KODEX_|DSH_)/i.test(key) ||
      /(?:API[_-]?KEY|ACCESS[_-]?TOKEN|AUTH[_-]?TOKEN|SECRET|CREDENTIAL)/i.test(key)
    ) {
      delete env[key];
    }
  }
  Object.assign(env, {
    CODEX_HOME: codexHome,
    HOME: tempRoot,
    USERPROFILE: tempRoot,
    APPDATA: transientDirs.appData,
    LOCALAPPDATA: transientDirs.localAppData,
    XDG_CONFIG_HOME: transientDirs.xdgConfig,
    XDG_DATA_HOME: transientDirs.xdgData,
    XDG_CACHE_HOME: transientDirs.xdgCache,
    TEMP: transientDirs.temp,
    TMP: transientDirs.temp,
    NO_PROXY: "127.0.0.1,localhost",
    no_proxy: "127.0.0.1,localhost",
    RUST_LOG: "warn",
    NO_COLOR: "1",
  });
  return env;
}

function startProviderGuard() {
  const requests = [];
  const server = http.createServer((request, response) => {
    requests.push({ method: request.method, url: request.url });
    request.resume();
    request.on("end", () => {
      response.writeHead(503, { "content-type": "application/json" });
      response.end(JSON.stringify({ error: { message: "offline probe guard: unexpected provider request" } }));
    });
  });
  server.unref();
  return new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      if (!address || typeof address === "string") {
        reject(new Error("provider guard did not expose a TCP port"));
        return;
      }
      resolve({ server, requests, origin: `http://127.0.0.1:${address.port}` });
    });
  });
}

function closeProviderGuard(server) {
  if (!server.listening) return Promise.resolve();
  return new Promise((resolve, reject) => {
    server.close((error) => (error ? reject(error) : resolve()));
    server.closeAllConnections?.();
  });
}

function samePath(left, right) {
  const normalize = (value) => {
    const normalized = path.resolve(value).replace(/[\\/]+$/, "");
    return process.platform === "win32" ? normalized.toLowerCase() : normalized;
  };
  return normalize(left) === normalize(right);
}

function isWithin(parent, candidate) {
  const relative = path.relative(parent, candidate);
  return relative === "" || (!relative.startsWith("..") && !path.isAbsolute(relative));
}

function assert(condition, message) {
  if (!condition) throw new Error(message);
}

function errorDetail(error) {
  const parts = [error instanceof Error ? error.message : String(error)];
  if (error instanceof RpcError) {
    if (error.code !== undefined) parts.push(`code=${error.code}`);
    if (error.data !== undefined) parts.push(`data=${JSON.stringify(error.data)}`);
  }
  return parts.join("; ").slice(0, 4_000);
}

function isUnsupportedZeroTurnFork(error) {
  if (!(error instanceof RpcError)) return false;
  return /zero[ -]?turn|no turns|without turns|empty (?:thread|history|rollout)|no rollout|not materialized|at least one turn|last turn.*(?:missing|required|not found)|turn.*required/i.test(
    error.message,
  );
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  if (args.help) {
    console.log("Usage: node scripts/codex-app-server/probe-codex-app-server.mjs --binary FILE");
    return;
  }

  const binary = path.resolve(args.binary);
  assert(statSync(binary).isFile(), `--binary is not a file: ${binary}`);
  const checks = [];
  const record = (name, status, detail) => {
    const entry = { name, status, detail };
    checks.push(entry);
    console.log(`${status.toUpperCase()} ${name}: ${detail}`);
  };
  const check = async (name, operation) => {
    try {
      const detail = await operation();
      record(name, "pass", detail ?? "ok");
    } catch (error) {
      record(name, error instanceof SkipCheck ? "skip" : "fail", errorDetail(error));
    }
  };

  let tempRoot;
  let codexHome;
  let workspace;
  let client;
  let guard;
  let startResult;
  let resumeResult;
  let listedModels;
  let unknownFixture;
  const cleanup = { childStopped: false, guardStopped: false, tempRemoved: false, errors: [] };

  try {
    tempRoot = mkdtempSync(path.join(tmpdir(), "kodex-codex-app-server-probe-"));
    codexHome = path.join(tempRoot, "codex-home");
    workspace = path.join(tempRoot, "workspace");
    const transientDirs = {
      appData: path.join(tempRoot, "appdata-roaming"),
      localAppData: path.join(tempRoot, "appdata-local"),
      xdgConfig: path.join(tempRoot, "xdg-config"),
      xdgData: path.join(tempRoot, "xdg-data"),
      xdgCache: path.join(tempRoot, "xdg-cache"),
      temp: path.join(tempRoot, "tmp"),
    };
    for (const directory of [codexHome, workspace, ...Object.values(transientDirs)]) {
      mkdirSync(directory, { recursive: true });
    }
    guard = await startProviderGuard();
    const catalogPath = path.join(codexHome, "probe-model-catalog.json");
    writeFileSync(catalogPath, JSON.stringify(createStaticCatalog()), "utf8");
    const config = [
      `model = ${JSON.stringify(MODEL)}`,
      `model_provider = ${JSON.stringify(PROVIDER)}`,
      `model_catalog_json = ${JSON.stringify(catalogPath)}`,
      'approval_policy = "untrusted"',
      'sandbox_mode = "read-only"',
      "check_for_update_on_startup = false",
      "",
      `[model_providers.${PROVIDER}]`,
      'name = "Kodex Offline Probe Provider"',
      `base_url = ${JSON.stringify(`${guard.origin}/v1`)}`,
      'wire_api = "responses"',
      "requires_openai_auth = false",
      "request_max_retries = 0",
      "stream_max_retries = 0",
      "",
    ].join("\n");
    writeFileSync(path.join(codexHome, "config.toml"), config, "utf8");
    unknownFixture = createUnknownRollout(codexHome, workspace);
    client = new CodexAppServer(
      binary,
      workspace,
      createIsolatedEnv(tempRoot, codexHome, transientDirs),
    );

    await check("initialize → initialized", async () => {
      const initialized = await client.request("initialize", {
        clientInfo: {
          name: "kodex_app_server_probe",
          title: "Kodex app-server offline probe",
          version: "1.0.0",
        },
        capabilities: { experimentalApi: true },
      });
      assert(initialized && typeof initialized.userAgent === "string", "initialize omitted userAgent");
      assert(samePath(initialized.codexHome, codexHome), `wrong CODEX_HOME: ${initialized.codexHome}`);
      await client.notify("initialized");
      const outbound = client.wire.filter((entry) => entry.direction === "out");
      assert(outbound[0]?.method === "initialize", "initialize was not the first outbound message");
      assert(outbound[1]?.method === "initialized", "initialized did not immediately follow initialize");
      return `${initialized.userAgent}; isolated codexHome=${initialized.codexHome}`;
    });

    const threadConfig = () => ({
      model: MODEL,
      modelProvider: PROVIDER,
      cwd: workspace,
      approvalPolicy: "untrusted",
      sandbox: "read-only",
      config: { mcp_servers: {} },
      developerInstructions: DEVELOPER_MARKER,
    });

    await check("thread/start exact thread-scoped config", async () => {
      assert(client.wire.some((entry) => entry.method === "initialized"), "initialize dependency failed");
      startResult = await client.request("thread/start", {
        ...threadConfig(),
        ephemeral: false,
      });
      const thread = startResult?.thread;
      assert(thread && typeof thread.id === "string" && thread.id.length > 0, "missing thread id");
      assert(thread.ephemeral === false, "read/list/resume fixture must be durable inside temporary home");
      assert(thread.turns?.length === 0, "new thread unexpectedly contains turns");
      assert(startResult.model === MODEL, `unexpected model: ${startResult.model}`);
      assert(startResult.modelProvider === PROVIDER, `unexpected provider: ${startResult.modelProvider}`);
      assert(samePath(startResult.cwd, workspace), `wrong cwd: ${startResult.cwd}`);
      assert(startResult.approvalPolicy === "untrusted", `wrong approvalPolicy: ${startResult.approvalPolicy}`);
      assert(startResult.sandbox?.type === "readOnly", `wrong sandbox: ${JSON.stringify(startResult.sandbox)}`);
      assert(thread.path, "durable thread did not return a rollout path");
      // A zero-turn thread advertises its future rollout path but does not
      // materialize the file until the first user message. Verify containment
      // lexically instead of requiring the file to exist yet.
      assert(
        isWithin(path.resolve(codexHome), path.resolve(thread.path)),
        `thread escaped temporary CODEX_HOME: ${thread.path}`,
      );
      const started = await client.waitForNotification(
        "thread/started",
        (params) => params?.thread?.id === thread.id,
      );
      assert(started.thread.turns?.length === 0, "thread/started unexpectedly replayed turns");
      return `thread=${thread.id}; cwd/approval/readOnly/model/provider accepted; config.mcp_servers={} and developerInstructions marker accepted`;
    });

    await check("ephemeral thread/start boundary", async () => {
      const result = await client.request("thread/start", {
        ...threadConfig(),
        ephemeral: true,
      });
      assert(result?.thread?.id, "ephemeral thread/start omitted id");
      assert(result.thread.ephemeral === true, "ephemeral thread was not marked ephemeral");
      assert(result.thread.path === null, `ephemeral thread exposed a durable path: ${result.thread.path}`);
      assert(result.thread.turns?.length === 0, "ephemeral thread unexpectedly replayed turns");
      return `ephemeral thread=${result.thread.id}; path=null; turns=0`;
    });

    await check("thread/read", async () => {
      assert(startResult?.thread?.id, "thread/start dependency failed");
      try {
        const result = await client.request("thread/read", {
          threadId: startResult.thread.id,
          includeTurns: true,
        });
        assert(result.thread.id === startResult.thread.id, "thread/read returned a different thread");
        assert(result.thread.turns?.length === 0, "thread/read expected zero turns");
        assert(result.thread.source === "appServer", `unexpected source: ${result.thread.source}`);
        return `read thread=${result.thread.id}; turns=0; source=${result.thread.source}`;
      } catch (error) {
        if (!/not materialized/i.test(errorDetail(error))) throw error;
        throw new SkipCheck(
          `pinned 0.146 behavior: ${errorDetail(error)} (zero-turn thread has no rollout yet)`,
        );
      }
    });

    await check("thread/list includes appServer and Unknown sources", async () => {
      assert(startResult?.thread?.id, "thread/start dependency failed");
      const result = await client.request("thread/list", {
        limit: 100,
        archived: false,
        cwd: workspace,
        sourceKinds: ["appServer", "unknown"],
      });
      const current = result.data.find((thread) => thread.id === startResult.thread.id);
      const unknown = result.data.find((thread) => thread.id === unknownFixture.id);
      assert(unknown, "thread/list omitted legacy Unknown-source rollout");
      assert(unknown.source === "unknown", `legacy fixture has wrong source: ${unknown.source}`);
      if (current) {
        assert(current.source === "appServer", `current thread has wrong source: ${current.source}`);
        return `sourceKinds=[appServer,unknown] returned current=${current.id} and legacy Unknown=${unknown.id}`;
      }
      return `sourceKinds=[appServer,unknown] returned legacy Unknown=${unknown.id}; zero-turn current thread is not materialized/listed`;
    });

    await check("legacy Unknown fixture resume excludeTurns=true", async () => {
      resumeResult = await client.request("thread/resume", {
        threadId: unknownFixture.id,
        ...threadConfig(),
        excludeTurns: true,
      });
      assert(resumeResult.thread.id === unknownFixture.id, "resume changed the legacy thread id");
      assert(Array.isArray(resumeResult.thread.turns) && resumeResult.thread.turns.length === 0, "excludeTurns=true replayed turns");
      assert(resumeResult.model === MODEL, `resume changed model: ${resumeResult.model}`);
      assert(resumeResult.modelProvider === PROVIDER, `resume changed provider: ${resumeResult.modelProvider}`);
      assert(resumeResult.approvalPolicy === "untrusted", "resume lost untrusted approval policy");
      assert(resumeResult.sandbox?.type === "readOnly", "resume lost read-only sandbox");
      assert(samePath(resumeResult.cwd, workspace), "resume changed cwd");
      return `thread=${resumeResult.thread.id}; turns=[]; legacy Unknown fixture resumed without replay`;
    });

    await check("model/list", async () => {
      const result = await client.request("model/list", { limit: 100, includeHidden: true });
      assert(Array.isArray(result.data), "model/list omitted data array");
      listedModels = result.data;
      const model = result.data.find((entry) => entry.model === MODEL || entry.id === MODEL);
      assert(model, `model/list omitted ${MODEL}`);
      const efforts = model.supportedReasoningEfforts.map((entry) => entry.reasoningEffort);
      assert(efforts.includes("low"), `model/list omitted low effort: ${efforts.join(",")}`);
      return `models=${result.data.length}; ${MODEL} efforts=[${efforts.join(",")}]; nextCursor=${result.nextCursor ?? "null"}`;
    });

    await check("thread/settings/update writes only current model/effort without model request", async () => {
      assert(startResult?.thread?.id, "thread/start dependency failed");
      const current = resumeResult ?? startResult;
      const listed = listedModels?.find((entry) => entry.model === current.model || entry.id === current.model);
      const effort = current.reasoningEffort ?? listed?.defaultReasoningEffort;
      assert(current.model && effort, "could not determine current model/effort");
      const beforeRequests = guard.requests.length;
      const beforeTurnNotifications = client.notifications.filter((entry) => entry.method === "turn/started").length;
      const result = await client.request("thread/settings/update", {
        threadId: startResult.thread.id,
        model: current.model,
        effort,
      });
      await delay(250);
      const providerRequests = guard.requests.slice(beforeRequests);
      const turnNotifications = client.notifications.filter((entry) => entry.method === "turn/started").length - beforeTurnNotifications;
      assert(result && Object.keys(result).length === 0, `unexpected settings response: ${JSON.stringify(result)}`);
      assert(providerRequests.length === 0, `settings/update caused provider requests: ${JSON.stringify(providerRequests)}`);
      assert(turnNotifications === 0, "settings/update started a turn");
      return `accepted {threadId,model:${current.model},effort:${effort}} only; providerRequests=0; turnStarted=0`;
    });

    await check("thread/fork legal zero-turn boundary", async () => {
      assert(startResult?.thread?.id, "thread/start dependency failed");
      try {
        const result = await client.request("thread/fork", {
          threadId: startResult.thread.id,
          ...threadConfig(),
          ephemeral: true,
          excludeTurns: true,
        });
        assert(result.thread.id !== startResult.thread.id, "fork reused the source thread id");
        assert(result.thread.forkedFromId === startResult.thread.id, `wrong forkedFromId: ${result.thread.forkedFromId}`);
        assert(result.thread.ephemeral === true, "fork was not ephemeral");
        assert(result.thread.path === null, `ephemeral fork has durable path: ${result.thread.path}`);
        assert(result.thread.turns?.length === 0, "zero-turn fork returned turns");
        assert(result.approvalPolicy === "untrusted", "fork lost untrusted approval policy");
        assert(result.sandbox?.type === "readOnly", "fork lost read-only sandbox");
        return `zero-turn fork supported; child=${result.thread.id}; forkedFromId=${startResult.thread.id}; ephemeral=true`;
      } catch (error) {
        if (!isUnsupportedZeroTurnFork(error)) throw error;
        throw new SkipCheck(`pinned binary rejected the legal zero-turn fork boundary: ${errorDetail(error)}`);
      }
    });

    await check("account/read without token refresh", async () => {
      const result = await client.request("account/read", { refreshToken: false });
      assert(Object.hasOwn(result, "account"), "account/read omitted account");
      assert(Object.hasOwn(result, "requiresOpenaiAuth"), "account/read omitted requiresOpenaiAuth");
      assert(result.account === null, `isolated account should be null, got ${JSON.stringify(result.account)}`);
      assert(result.requiresOpenaiAuth === false, `custom provider unexpectedly requires OpenAI auth: ${result.requiresOpenaiAuth}`);
      return "account=null; requiresOpenaiAuth=false; no normal user login read";
    });

    await check("no turn or provider/API model request", async () => {
      const forbiddenWire = client.wire.filter(
        (entry) => entry.direction === "out" && /^(?:turn\/|review\/|thread\/compact)/.test(entry.method ?? ""),
      );
      assert(forbiddenWire.length === 0, `forbidden turn methods sent: ${JSON.stringify(forbiddenWire)}`);
      assert(guard.requests.length === 0, `loopback provider received requests: ${JSON.stringify(guard.requests)}`);
      const turnNotifications = client.notifications.filter((entry) => /^turn\//.test(entry.method));
      assert(turnNotifications.length === 0, `turn notifications observed: ${JSON.stringify(turnNotifications)}`);
      return `outboundMethods=[${[...new Set(client.wire.filter((entry) => entry.direction === "out").map((entry) => entry.method))].join(",")}]; providerRequests=0; turnNotifications=0`;
    });
  } catch (error) {
    record("probe setup/runtime", "fail", errorDetail(error));
  } finally {
    if (client) {
      try {
        const closeInfo = await client.stop();
        cleanup.childStopped = true;
        cleanup.childExit = closeInfo;
      } catch (error) {
        cleanup.errors.push(errorDetail(error));
      }
    } else {
      cleanup.childStopped = true;
    }
    if (guard) {
      try {
        await closeProviderGuard(guard.server);
        cleanup.guardStopped = true;
      } catch (error) {
        cleanup.errors.push(errorDetail(error));
      }
    } else {
      cleanup.guardStopped = true;
    }
    if (tempRoot) {
      try {
        rmSync(tempRoot, { recursive: true, force: true, maxRetries: 8, retryDelay: 150 });
        cleanup.tempRemoved = true;
      } catch (error) {
        cleanup.errors.push(errorDetail(error));
      }
    } else {
      cleanup.tempRemoved = true;
    }
    record(
      "child process and temporary directory cleanup",
      cleanup.errors.length === 0 && cleanup.childStopped && cleanup.guardStopped && cleanup.tempRemoved ? "pass" : "fail",
      cleanup.errors.length === 0
        ? `childStopped=${cleanup.childStopped}; guardStopped=${cleanup.guardStopped}; tempRemoved=${cleanup.tempRemoved}`
        : cleanup.errors.join(" | "),
    );

    const failed = checks.filter((entry) => entry.status === "fail").length;
    const skipped = checks.filter((entry) => entry.status === "skip").length;
    const summary = {
      success: failed === 0,
      status: failed === 0 ? (skipped > 0 ? "passed-with-skips" : "passed") : "failed",
      binary,
      pinnedBehavior: "actual execution; no capability inferred from source alone",
      temporaryCodexHome: codexHome ?? null,
      temporaryWorkspace: workspace ?? null,
      unknownSourceFixture: unknownFixture?.id ?? null,
      counts: { total: checks.length, passed: checks.length - failed - skipped, failed, skipped },
      checks,
      outboundMethods: client
        ? [...new Set(client.wire.filter((entry) => entry.direction === "out").map((entry) => entry.method))]
        : [],
      unexpectedServerRequests: client?.serverRequests ?? [],
      loopbackProviderRequests: guard?.requests ?? [],
      cleanup,
    };
    console.log(`JSON_SUMMARY ${JSON.stringify(summary)}`);
    if (failed > 0) process.exitCode = 1;
  }
}

main().catch((error) => {
  console.error(`FAIL probe launcher: ${errorDetail(error)}`);
  console.log(`JSON_SUMMARY ${JSON.stringify({ success: false, status: "failed", error: errorDetail(error) })}`);
  process.exitCode = 1;
});
