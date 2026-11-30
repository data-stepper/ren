# ren

A human-first kanban board with a coordinator agent. It runs on your machine,
in your shell, and you control it from Chrome on `localhost`. There is no global
server and no multi-user mode.

You create tickets and can edit their title, description, acceptance criteria,
priority, labels, and comments at any time. A coordinator owns each
ticket: it spawns parallel subagents, wakes when they finish or fail, has an
independent reviewer verify every criterion, runs a workflow retro, and moves
the ticket to done. Humans never move tickets.

## What ren is

Ren is a local, single-user coding agent built around a ticket board instead of
a chat transcript. You create tickets with acceptance criteria; a coordinator
agent per ticket fans work out to parallel subagents, an independent reviewer
checks every criterion against fresh evidence, and a mandatory retro turns
feedback into followups. The goal ([docs/vision.md](docs/vision.md)) is to move
faster than a single serial agent loop by parallelizing well-scoped work while
keeping the human's view small, structured, and actionable.

Ren is one Rust binary: a localhost axum server (REST for cold loads, WebSocket
for live events), a SQLite event log, and an embedded Leptos/WASM board. It
talks to models through an OpenAI-compatible chat-completions client (OpenRouter
by default, DeepSeek models). Builtin filesystem and shell tools are
scope-guarded, and project tools come from MCP stdio servers. There is no global
server, no account, and no multi-user mode.

## How ren compares

| Agent | Shape | Where ren differs |
|---|---|---|
| Claude Code | Proprietary terminal agent; one interactive session, permission prompts, MCP | Ren is open-source and local-first, and organizes work as a parallel ticket board rather than one conversation. Claude Code is far more mature and polished. |
| Aider | Open-source Python CLI pair programmer; git-commit-centric; many models | Ren adds a coordinator/subagent/reviewer workflow and a board UI. Aider is a single loop and much more battle-tested. |
| Cursor | Proprietary AI IDE (VS Code fork) with inline edits and agent mode | Ren is a headless local server plus board, not an editor. Cursor has a richer in-editor experience. |
| OpenAI Codex CLI | Open-source terminal agent; sandboxed execution; OpenAI models | Ren is model-agnostic via OpenRouter and board-driven. Codex CLI is a single-session agent with stronger sandboxing. |
| OpenHands | Open-source autonomous SWE platform; Docker sandbox; web UI; multi-agent | Both are open-source and multi-agent. Ren is smaller, single-user, local-only, and has no sandbox yet. |

Ren is younger and less mature than all of these. It has no sandboxing
([docs/roadmap.md](docs/roadmap.md)), no multi-user or hosted mode, and its
reliability hardening ([PLAN.md](PLAN.md)) is still in progress. Its bet is the
context bridge and the parallel ticket workflow, not a better chat loop.

## Status

The board, single-binary server, SQLite event log, WebSocket live updates,
coordinator, subagents, builtin tools, MCP project tools, and embedded Leptos
frontend work. The v2 hardening in [PLAN.md](PLAN.md) makes completion, failure
recovery, human interaction, and the UI reliable enough for the “Ren builds Ren”
milestone.

## Build

Requires `rustup`, the `wasm32-unknown-unknown` target, `trunk`, and `just`.

```bash
rustup target add wasm32-unknown-unknown
cargo install trunk just        # or: brew install trunk just

just build                      # builds the WASM board, then the ren binary
```

The release binary embeds the WASM frontend, so it is a single artifact.

## Run

```bash
just run                        # debug build; opens Chrome on a free localhost port
./target/release/ren            # release build
./target/release/ren serve --no-open
```

Shell commands:

```bash
ren add "Add a --json flag" --ac "help mentions --json"
ren list
ren stop 3 --reason "waiting on a decision"
ren reopen 3
ren config schema
```

A live run needs `OPENROUTER_API_KEY`. Without it the board still works; tickets
block when the coordinator tries to call the model. The default model family is
DeepSeek through OpenRouter.

## What lives in `.ren/`

| Path | Purpose |
|---|---|
| `ren.db` | Board: tickets, events, agent runs, questions, proposals |
| `workflow.toml` | Typed knobs: models, limits, workspace mode, bash policy |
| `COORDINATOR.md` | Prose appended to the coordinator system prompt |
| `tools.toml` | MCP stdio servers exposed as project tools |
| `logs/` | JSONL diagnostics |
| `server.json` | Running server URL, used by shell commands |

See [docs/configuration.md](docs/configuration.md).

## Documentation

- [Vision](docs/vision.md): why Ren exists, goals, non-goals, principles.
- [Goals](docs/goals.md): the ticket workflow and its invariants.
- [Architecture](docs/architecture.md): runtime, protocols, context bridge,
  failure semantics, locking, parallelism.
- [UI](docs/ui.md): the wooden board design and detail hierarchy.
- [Decisions](docs/decisions.md): the materialized design decisions.
- [Plan](PLAN.md): the v2 implementation plan.

Development setup and gates are in [docs/development.md](docs/development.md).

## License

Apache-2.0. See `LICENSE`.
