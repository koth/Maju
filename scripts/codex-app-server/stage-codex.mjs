#!/usr/bin/env node

import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  rmSync,
  statSync,
} from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, "../..");
const manifest = JSON.parse(
  readFileSync(path.join(scriptDir, "codex-version.json"), "utf8"),
);
const binaryName = process.platform === "win32" ? "codex.exe" : "codex";
const expectedHost = expectedHostTriple();

if (expectedHost && expectedHost !== `${process.platform}-${process.arch}`) {
  console.error(
    `[codex:stage] Host platform mismatch: expected ${expectedHost}, got ${process.platform}-${process.arch}.`,
  );
  process.exit(1);
}

const source = findSource();
if (!source) {
  console.error(
    "[codex:stage] Missing native Codex binary. Set KODEX_CODEX_BINARY, or build the pinned source into target/codex-pinned/<target>/release.",
  );
  process.exit(1);
}

const version = spawnSync(source, ["--version"], { encoding: "utf8" });
if (version.status !== 0) {
  console.error(`[codex:stage] ${source} --version failed`);
  process.exit(1);
}
const versionText = `${version.stdout ?? ""}${version.stderr ?? ""}`.trim();
if (!versionText.includes(manifest.packageVersion)) {
  console.error(
    `[codex:stage] Binary version '${versionText}' does not match pinned ${manifest.packageVersion}`,
  );
  process.exit(1);
}

const destinations = [
  path.join(repoRoot, "apps", "desktop", "src-tauri", "resources", "codex"),
];
const releaseResourceDir = path.join(repoRoot, "target", "release", "bundled-codex");
if (existsSync(releaseResourceDir)) destinations.push(releaseResourceDir);

for (const destination of destinations) {
  stage(source, destination);
}

const { size } = statSync(source);
console.log(`[codex:stage] staged ${binaryName} (${size} bytes) from ${source}`);

function findSource() {
  const candidates = [];
  if (process.env.KODEX_CODEX_BINARY) candidates.push(process.env.KODEX_CODEX_BINARY);

  const target = process.env.KODEX_CODEX_TARGET;
  const targetDirs = target ? [target] : [];
  for (const targetDir of targetDirs) {
    candidates.push(
      path.join(repoRoot, "target", "codex-pinned", targetDir, "release", binaryName),
      path.join(repoRoot, "target", targetDir, "release", binaryName),
    );
  }
  candidates.push(
    path.join(repoRoot, "target", "release", binaryName),
    path.join(repoRoot, "target", "debug", binaryName),
  );
  return candidates.find((candidate) => existsSync(candidate));
}

function stage(sourcePath, destinationDir) {
  mkdirSync(destinationDir, { recursive: true });
  for (const stale of ["codex", "codex.exe", "codex-version.json", "codex-version.txt"]) {
    rmSync(path.join(destinationDir, stale), { force: true, recursive: true });
  }
  const destination = path.join(destinationDir, binaryName);
  copyFileSync(sourcePath, destination);
  copyFileSync(path.join(scriptDir, "codex-version.json"), path.join(destinationDir, "codex-version.json"));
  if (process.platform !== "win32") chmodSync(destination, 0o755);
  adHocSignMacos(destination);
  console.log(`[codex:stage] ${sourcePath} -> ${destination}`);
}

function expectedHostTriple() {
  const platform = process.env.KODEX_EXPECTED_PLATFORM;
  const arch = process.env.KODEX_EXPECTED_ARCH;
  if (!platform && !arch) return null;
  return `${platform ?? process.platform}-${arch ?? process.arch}`;
}

function adHocSignMacos(binaryPath) {
  if (process.platform !== "darwin") return;
  const result = spawnSync("codesign", ["--force", "--sign", "-", binaryPath], {
    encoding: "utf8",
  });
  if (result.status === 0) return;
  console.error(
    `[codex:stage] failed to ad-hoc sign ${binaryPath}: ${(result.stderr ?? "").trim()}`,
  );
  process.exit(result.status ?? 1);
}
