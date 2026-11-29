# mock-codex-app-server

A standalone, scriptable fake for Codex's stdio app-server JSONL protocol. It is a test tool only; it does not contain or launch the production Kodex bridge.

The crate has its own empty `[workspace]`, so building it does not add it to or modify the repository's root Cargo workspace.

## Run

```sh
cargo run --manifest-path tools/mock-codex-app-server/Cargo.toml -- \
  --scenario tools/mock-codex-app-server/fixtures/scenarios/initialize-and-agent-turn.json
```

- Stdin: one client JSON-RPC-like envelope per line.
- Stdout: one server envelope per line, flushed after every message; no logs and no `jsonrpc` member.
- Stderr: scenario and wire diagnostics.
- Input is matched in scenario order. A mismatch, malformed envelope, or premature EOF produces a stderr error and a non-zero exit.
- The process exits successfully immediately after the final step's output is flushed.

## Scenario format

Each step names one expected input and zero or more raw output envelopes:

```json
{
  "name": "small-example",
  "steps": [
    {
      "name": "initialize",
      "expect": {
        "kind": "request",
        "method": "initialize",
        "id": 0,
        "params": {"clientInfo": {"name": "kodex"}}
      },
      "send": [
        {"id": "${request.id}", "result": {"userAgent": "mock"}}
      ]
    },
    {
      "name": "initialized",
      "expect": {"kind": "notification", "method": "initialized"},
      "send": []
    }
  ]
}
```

`expect.kind` is `request`, `notification`, or `response`. The envelope classifier distinguishes a client response (`id` plus `result`/`error`, with no `method`) from a server request (`id` plus `method`) and a notification (`method` without `id`). Expected objects are recursive subsets, so additive actual fields are allowed; expected arrays must have the same length and ordered matching elements.

Output templates preserve id types:

- `${request.id}` uses the current input request/response id.
- `${steps.STEP_NAME.id}` uses an earlier step's id, allowing a later step to answer requests out of order.

For example, numeric `1` remains a JSON number and string `"1"` remains a JSON string. All output is validated before writing, including rejection of any `jsonrpc` member.

## Fixture corpus

| Scenario | Coverage |
| --- | --- |
| `fixtures/scenarios/initialize-and-agent-turn.json` | `initialize`/`initialized`, `thread/start`, `turn/start`, agent item started/deltas/completed, additive envelope/payload fields, unknown notification, unknown server request and `-32601` client error |
| `fixtures/scenarios/command-approval.json` | Command execution item, string approval request id, `item/commandExecution/requestApproval`, independent numeric unknown request id, reverse-order answers, `serverRequest/resolved`, output delta and authoritative completed item |
| `fixtures/scenarios/resume-steer-interrupt.json` | Metadata-only `thread/resume` with `excludeTurns`, `turn/start`, `turn/steer(expectedTurnId)`, `turn/interrupt`, interrupted completion |
| `fixtures/scenarios/out-of-order-overload.json` | Simultaneous numeric `1` and string `"1"` request ids, reverse-order responses, retryable `-32001` overload, successful turn retry and reasoning item lifecycle |

`fixtures/wire/envelopes.jsonl` is a compact raw-wire corpus containing request, notification, result response, error response, numeric/string ids, additive `trace` metadata, unknown methods, and `-32001`.

## Test

```sh
cargo test --manifest-path tools/mock-codex-app-server/Cargo.toml
```

Unit tests cover envelope classification, id separation, additive-field matching, template expansion, strict mismatch/EOF behavior, and out-of-order execution. Integration tests spawn the real binary for every checked-in scenario and verify stdout JSONL, stderr logging, handshake, lifecycle messages, approvals, interruption, response order, and overload payloads.
