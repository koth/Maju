# Codex app-server version pin

`codex-version.json` is the authoritative runtime/protocol pin for Kodex's direct Codex backend.

- Runtime version: `0.146.0` (`rust-v0.146.0`)
- Full source revision: `e363b08c9175ac1cbe5893615dd2cb9ddf95043b`
- Protocol crate: `codex-app-server-protocol`
- Native runtime package/binary: `codex-cli` / `codex`
- Linux sandbox companion: `codex-linux-sandbox` at the same revision

The bridge obtains official protocol Rust types from this Git revision. Release builds must obtain the native `codex` binary and Linux sandbox companion from the same revision; an arbitrary PATH-installed Codex is not a compatible substitute.

Run the static pin check from the repository root:

```sh
node scripts/codex-app-server/verify-codex-version.mjs
```

When a matched native binary is available, also verify its reported version and generated protocol surface:

```sh
node scripts/codex-app-server/verify-codex-version.mjs --binary /path/to/codex --schema
```

Schema generation writes to a temporary directory and does not modify the repository or Codex home. To upgrade Codex, change the version/tag/commit in the manifest, protocol dependency, and release inputs together; regenerate and review the schema/fixtures in that same change.
