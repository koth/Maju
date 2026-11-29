#!/usr/bin/env node

import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, "../..");
const manifest = JSON.parse(
  readFileSync(path.join(scriptDir, "codex-version.json"), "utf8"),
);

const source = process.env.KODEX_CODEX_SOURCE
  ? path.resolve(process.env.KODEX_CODEX_SOURCE)
  : null;
if (!source || !existsSync(path.join(source, "codex-rs", "Cargo.toml"))) {
  console.error(
    "[codex:build] Set KODEX_CODEX_SOURCE to the pinned openai/codex checkout containing codex-rs/.",
  );
  process.exit(1);
}

const actual = spawnSync("git", ["-C", source, "rev-parse", "HEAD"], {
  encoding: "utf8",
});
if (actual.status !== 0) {
  console.error(`[codex:build] Cannot read the source revision from ${source}.`);
  process.exit(1);
}
const revision = (actual.stdout ?? "").trim();
if (revision !== manifest.commit) {
  console.error(
    `[codex:build] Source revision ${revision} does not match pinned ${manifest.commit}.`,
  );
  process.exit(1);
}

const target =
  process.env.KODEX_CODEX_TARGET || hostTargetTriple();
const targetDir = path.join(repoRoot, "target", "codex-pinned");
const args = [
  "build",
  "--manifest-path",
  path.join(source, "codex-rs", "Cargo.toml"),
  "-p",
  "codex-cli",
  "--release",
  "--locked",
  "--target",
  target,
];
console.log(`[codex:build] cargo ${args.join(" ")}`);
const build = spawnSync("cargo", args, {
  stdio: "inherit",
  env: { ...process.env, CARGO_TARGET_DIR: targetDir },
});
if (build.status !== 0) process.exit(build.status ?? 1);

const binaryName = target.includes("windows") ? "codex.exe" : "codex";
const built = path.join(targetDir, target, "release", binaryName);
if (!existsSync(built)) {
  console.error(`[codex:build] expected binary missing: ${built}`);
  process.exit(1);
}
console.log(`[codex:build] built ${built}; run codex:server:stage next.`);

function hostTargetTriple() {
  const result = spawnSync("rustc", ["-vV"], { encoding: "utf8" });
  if (result.status !== 0) {
    console.error("[codex:build] rustc -vV failed; set KODEX_CODEX_TARGET.");
    process.exit(1);
  }
  const line = (result.stdout ?? "")
    .split(/\r?\n/)
    .find((line) => line.startsWith("host: "));
  if (!line) {
    console.error("[codex:build] rustc host triple missing; set KODEX_CODEX_TARGET.");
    process.exit(1);
  }
  return line.slice("host: ".length).trim();
}
