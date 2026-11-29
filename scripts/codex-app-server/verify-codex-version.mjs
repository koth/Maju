#!/usr/bin/env node

import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, "../..");
const manifest = JSON.parse(
  readFileSync(path.join(scriptDir, "codex-version.json"), "utf8"),
);
const args = parseArgs(process.argv.slice(2));

if (args.help) {
  console.log(
    "Usage: node scripts/codex-app-server/verify-codex-version.mjs [--source DIR] [--binary FILE] [--schema]",
  );
  process.exit(0);
}

const failures = [];
const check = (condition, message) => {
  if (!condition) failures.push(message);
};

const bridgeManifestPath = path.join(
  repoRoot,
  "crates",
  "codex-app-server-bridge",
  "Cargo.toml",
);
const bridgeManifest = readFileSync(bridgeManifestPath, "utf8");
check(
  bridgeManifest.includes(
    `codex-app-server-protocol = { git = "https://github.com/openai/codex", rev = "${manifest.commit}" }`,
  ),
  `${bridgeManifestPath} must pin codex-app-server-protocol to ${manifest.commit}`,
);

const lockPath = path.join(repoRoot, "Cargo.lock");
const lock = readFileSync(lockPath, "utf8");
const packageBlocks = lock.split("[[package]]").slice(1);
const protocolBlock = packageBlocks.find((block) =>
  block.includes(`name = "${manifest.protocolPackage}"`),
);
check(Boolean(protocolBlock), `${lockPath} has no ${manifest.protocolPackage} package`);
if (protocolBlock) {
  check(
    protocolBlock.includes(`#${manifest.commit}"`),
    `${manifest.protocolPackage} Cargo.lock source must resolve to ${manifest.commit}`,
  );
  check(
    protocolBlock.includes(`rev=${manifest.commit}`),
    `${manifest.protocolPackage} Cargo.lock source must select rev ${manifest.commit}`,
  );
}

if (args.source) {
  const result = spawnSync("git", ["-C", args.source, "rev-parse", "HEAD"], {
    encoding: "utf8",
  });
  check(result.status === 0, `failed to resolve source HEAD in ${args.source}`);
  if (result.status === 0) {
    check(
      result.stdout.trim() === manifest.commit,
      `source HEAD ${result.stdout.trim()} does not match ${manifest.commit}`,
    );
  }
}

let binaryVersion;
if (args.binary) {
  const result = spawnSync(args.binary, ["--version"], { encoding: "utf8" });
  check(result.status === 0, `failed to execute ${args.binary} --version`);
  const output = `${result.stdout ?? ""}\n${result.stderr ?? ""}`.trim();
  if (result.status === 0) {
    binaryVersion = output;
    check(
      new RegExp(`(^|\\s)${escapeRegExp(manifest.packageVersion)}(\\s|$)`).test(
        output,
      ),
      `binary version '${output}' does not include ${manifest.packageVersion}`,
    );
  }
}

if (args.schema) {
  check(Boolean(args.binary), "--schema requires --binary");
  if (args.binary && binaryVersion && !failures.length) {
    const out = mkdtempSync(path.join(tmpdir(), "kodex-codex-schema-"));
    try {
      const result = spawnSync(
        args.binary,
        [
          "app-server",
          "generate-json-schema",
          "--experimental",
          "--out",
          out,
        ],
        { encoding: "utf8" },
      );
      check(
        result.status === 0,
        `schema generation failed: ${`${result.stdout ?? ""}\n${result.stderr ?? ""}`.trim()}`,
      );
      if (result.status === 0) {
        verifySchema(out, "ClientRequest.json", manifest.requiredClientMethods, failures);
        verifySchema(out, "ServerRequest.json", manifest.requiredServerRequests, failures);
        verifySchema(out, "ServerNotification.json", manifest.requiredNotifications, failures);
      }
    } finally {
      rmSync(out, { recursive: true, force: true });
    }
  }
}

if (failures.length) {
  for (const failure of failures) console.error(`FAIL: ${failure}`);
  process.exit(1);
}

console.log(
  `Codex pin OK: ${manifest.packageVersion} ${manifest.tag} ${manifest.commit}`,
);
if (args.binary) console.log(`Codex binary OK: ${args.binary} (${binaryVersion})`);
if (args.schema) console.log("Codex generated app-server schema surface OK");

function parseArgs(argv) {
  const parsed = { help: false, schema: false, source: null, binary: null };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--help" || arg === "-h") parsed.help = true;
    else if (arg === "--schema") parsed.schema = true;
    else if (arg === "--source") parsed.source = requireValue(argv, ++index, arg);
    else if (arg === "--binary") parsed.binary = requireValue(argv, ++index, arg);
    else throw new Error(`unknown argument: ${arg}`);
  }
  return parsed;
}

function requireValue(argv, index, flag) {
  const value = argv[index];
  if (!value) throw new Error(`${flag} requires a value`);
  return value;
}

function verifySchema(out, fileName, methods, failures) {
  const file = path.join(out, fileName);
  let schema;
  try {
    schema = readFileSync(file, "utf8");
  } catch (error) {
    failures.push(`missing generated schema ${fileName}: ${error.message}`);
    return;
  }
  for (const method of methods) {
    if (!schema.includes(`\"${method}\"`)) {
      failures.push(`${fileName} does not contain required method ${method}`);
    }
  }
}

function escapeRegExp(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}
