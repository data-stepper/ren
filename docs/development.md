# Development

Rust workspace. The current implementation plan is [PLAN.md](../PLAN.md). Code
rules are in [conventions.md](conventions.md); the behavioural contract is in
[goals.md](goals.md); the design is in [architecture.md](architecture.md) and
[ui.md](ui.md).

## Set up

```bash
rustup target add wasm32-unknown-unknown
cargo install trunk just

just build      # trunk build, then cargo build --release -p ren
```

## Gates

A change lands only when all of these pass:

```bash
cargo fmt --all --check
cargo clippy -p ren -p ren-types --all-targets -- -D warnings
cargo test -p ren -p ren-types
```

`just check` runs all three. `just web` rebuilds the frontend; `just run` runs
the debug binary.

## Run

```bash
just run
# or
cargo run -p ren -- serve --no-open
```

A live run needs `OPENROUTER_API_KEY`. Tests never call the network: they use
`ScriptedClient` and temp directories.

Only one server may own a workspace. Stop a running `ren` before changing the
database or running recovery tests. The v2 plan adds a workspace lock; until
then, a second `serve` can requeue live work.

## Layout

```
crates/
  ren-types/   shared DTOs, config shapes, wire messages (no IO, wasm-safe)
  ren/         native server, store, agent runtime, tools, CLI
    src/store/ SQLite schema, event log, claims, proposals, human interactions
    src/llm/   streaming client, SSE framer, tool-call accumulator
    src/tools/ builtin fs tools, scope guard, bash, MCP stdio client
    src/agent/ coordinator, subagents, timers, cancellation, wakeups
    src/server/ axum REST + WebSocket, embedded assets
    src/cli.rs clap commands
  ren-web/     Leptos CSR board (trunk)
```

The frontend is embedded into the binary with `rust-embed`. Debug builds read
`crates/ren-web/dist` from disk, so `trunk serve` can hot-reload.

## Making a change

1. Keep one logical change per branch.
2. Add or update the test that proves the behaviour.
3. Update the doc or schema the change makes stale.
4. Run `just check`.
5. Write the commit and pull request for a human: what changed and why.

## Design changes

The ticket workflow, agent capabilities, and enforced constraints are in
[goals.md](goals.md). The runtime protocol and failure semantics are in
[architecture.md](architecture.md). Configuration shapes are
`ren-types/src/config.rs`; change the schema version when the on-disk contract
changes. Update [decisions.md](decisions.md) when a durable decision changes.
