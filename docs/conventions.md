# Conventions

Rules for all code in this repository. If code and this document disagree, fix
one in the same change.

## Layout

- Crates live in `crates/`. `ren-types` is wasm-safe and has no IO.
- One module, one concern. Imports form an acyclic, layered graph.
- `ren` owns native behaviour. `ren-web` owns browser behaviour.
- Every module opens with a short module doc comment naming its responsibility.

## Formatting and gates

- `cargo fmt --all` and `cargo clippy -p ren -p ren-types --all-targets -- -D warnings`
  must pass.
- No warnings. Do not silence a lint without a one-line reason.

## Naming

- `snake_case` for modules, functions, variables. `CamelCase` for types.
- Public functions are verbs. Private helpers start with `_` only when unused.
- Constants are `SCREAMING_SNAKE`.
- Test names describe behaviour, not the function under test.

## Errors

- Use `anyhow::Result` at boundaries. Add context with `.context(...)`.
- Return an `error: ...` string for mistakes the model caused and must react to;
  the agent loop is the boundary that stringifies them.
- Panics are for programmer errors only, never for user or model input.
- It is acceptable to unwrap a poisoned local `Mutex`; the process is already
  compromised.
- Failure reports carry a machine-readable `reason` (`stream_error`,
  `max_turns`, `timeout`, `no_report`, `cancelled`).

## Async

- Never block the async runtime on IO or subprocesses. Use `tokio`.
- Hold locks only for short critical sections and never across `.await`.
- Long work runs in a spawned task. Cancellation uses `CancellationToken`.
- Race model calls and tool batches against cancellation so kills take effect
  immediately.

## Store

- One SQLite connection behind a mutex is enough for a single-user board.
- WAL, `synchronous=NORMAL`, `busy_timeout`, `foreign_keys=ON`.
- `ticket_events` is append-only. Every state change and agent action is an event.
- `human_interactions` records every human decision with before/after state.
- Token deltas are live-only; messages, tool results, verdicts, and decisions
  are persisted.
- Startup recovery runs only under the workspace lock and after the port binds.

## Tools

- Every filesystem path goes through `Scope::resolve` before it is touched.
- Check the changed-line budget before a write lands.
- `bash` is a capability: a subagent only gets the tool if the coordinator grants
  it, and `bash.allow` can further restrict commands.
- Declare `parallel_safe` and `resource` honestly. Writes return their path so
  same-path writes serialize.
- Tool results are truncated at the configured cap.

## Agents

- The coordinator cannot read, write, or run commands. It only talks to the
  human and to subagents.
- Only the coordinator moves tickets; legal transitions live in
  `agent/coordinator.rs`.
- Humans own and may edit ticket fields and acceptance criteria; every edit is audited in `human_interactions`. The coordinator must not edit acceptance criteria.
- Subagents cannot spawn subagents and cannot ask the human.
- Subagents finish only through `submit_report`; prose, max turns, and timeouts
  are not success.
- An independent reviewer verifies acceptance criteria from fresh evidence.
  Review and done require a passing reviewer report.
- The coordinator is woken on every subagent terminal state; `wait` returns a
  compact change summary, not full transcripts.

## Parallelism

- Respect the per-ticket subagent limit and the global model-request limit.
- Extra subagents are queued, not dropped.
- 429/5xx responses back off with jitter.

## Configuration

- `.ren/workflow.toml`, `.ren/COORDINATOR.md`, `.ren/tools.toml`.
- Change `schema_version` when the on-disk contract changes.
- The API key comes from the environment only.
- One process owns a workspace via `.ren/server.lock`; a second `ren serve`
  refuses.

## Testing

- Put integration tests in `crates/ren/tests/<area>.rs`.
- Inject the model with `ScriptedClient`. Never call the network.
- Pass explicit temp directories to anything that touches the filesystem.
- Plain `assert!`. Prefer a literal on the right-hand side.
- A few sharp tests beat broad shallow coverage.

## Documentation

- Write plainly and short. One source of truth per fact.
- Prefer concrete paths and symbol names over abstract description.
- When a rule changes, update this document in the same change.

## UI

- Context is summary-first. Raw JSON and full transcripts are opt-in.
- Live activity is off by default.
- The blocker zone is always visible and one-click where possible.
- The board and detail must stay readable with many parallel agents.
- Follow the hierarchy and theme in [ui.md](ui.md).
