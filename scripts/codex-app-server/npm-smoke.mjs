#!/usr/bin/env node
// Install the public npm Codex CLI into a throwaway prefix and smoke-test the
// same app-server handshake Kodex uses. This replaces native release builds.
import { spawn, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const packageSpec =
  process.env.KODEX_CODEX_NPM_PACKAGE || "@openai/codex@0.168.0";
const npm = process.platform === "win32" ? "npm.cmd" : "npm";
const dir = mkdtempSync(join(tmpdir(), "kodex-codex-npm-"));

function fail(message) {
  console.error(`codex npm smoke: ${message}`);
  process.exitCode = 1;
}

try {
  const installed = spawnSync(
    npm,
    ["install", "--prefix", dir, "--no-audit", "--no-fund", packageSpec],
    { encoding: "utf8", shell: process.platform === "win32" },
  );
  if (installed.status !== 0) {
    fail(
      `npm install failed\n${installed.error?.message || ""}\n${installed.stderr || installed.stdout}`,
    );
  } else {
    const binary = join(
      dir,
      "node_modules",
      ".bin",
      process.platform === "win32" ? "codex.cmd" : "codex",
    );
    const version = spawnSync(binary, ["--version"], {
      encoding: "utf8",
      shell: process.platform === "win32",
    });
    if (version.status !== 0) {
      fail(`codex --version failed\n${version.stderr || version.stdout}`);
    } else {
      console.log(`codex npm version: ${version.stdout.trim()}`);
      await initialize(binary);
    }
  }
} finally {
  try {
    rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
  } catch (error) {
    console.warn(`codex npm smoke: temporary directory cleanup deferred: ${error.message}`);
  }
}

function initialize(binary) {
  return new Promise((resolve) => {
    const home = join(dir, "home");
    mkdirSync(home, { recursive: true });
    const child = spawn(binary, ["app-server", "--stdio"], {
      stdio: ["pipe", "pipe", "pipe"],
      shell: process.platform === "win32",
      env: { ...process.env, CODEX_HOME: home },
    });
    let buffer = "";
    let stderr = "";
    let settled = false;
    const finish = (error) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      child.kill();
      if (error) fail(error);
      else console.log("codex npm app-server initialize: ok");
      resolve();
    };
    const timer = setTimeout(() => finish("initialize timed out"), 30_000);
    child.stdout.on("data", (chunk) => {
      buffer += chunk.toString();
      for (const line of buffer.split("\n")) {
        if (!line.trim()) continue;
        try {
          const message = JSON.parse(line);
          if (message.id === 1 && message.result) {
            finish();
            return;
          }
        } catch {
          // keep reading
        }
      }
    });
    child.stderr.on("data", (chunk) => {
      stderr += chunk.toString();
    });
    child.on("error", (error) => finish(error.message));
    child.on("exit", (code) =>
      finish(`app-server exited early (${code}): ${stderr.trim()}`),
    );
    child.stdin.write(
      `${JSON.stringify({
        id: 1,
        method: "initialize",
        params: { clientInfo: { name: "kodex", version: "smoke" }, capabilities: {} },
      })}\n`,
    );
  });
}
