# Contributing to ren

How to set up, what a good change looks like, and how to get it reviewed.

## Ground rules

- **The board is human-first.** Humans own intent and acceptance criteria. The
  coordinator owns progress and is the only agent that moves tickets.
- **Context is a bridge.** Summaries and decisions by default; raw detail on
  demand.
- **Constraints are code.** If a rule matters, it is a mechanism with a test,
  not a sentence in a prompt.
- **Minimalism wins.** Fewest roles, tools, files, lines, and tokens. Delete
  before you add.
- **One source of truth.** Durable information lives in its owning
  human-readable document.
- **Be kind.** Critique the change, not the person.

## Before you start

Read, in order:

1. `docs/vision.md`: why Ren exists, goals, and non-goals.
2. `PLAN.md`: the current implementation plan.
3. `docs/goals.md`: the board workflow and its invariants.
4. `docs/architecture.md`: runtime, protocols, failure semantics, locking.
5. `docs/ui.md`: the human surface.
6. `docs/configuration.md`: the `.ren/` files.
7. `docs/conventions.md`: rules for the code.
8. `docs/development.md`: setup and checks.
9. `docs/runbook/code-review.md`: how to review a change.

## Set up

```bash
rustup target add wasm32-unknown-unknown
cargo install trunk just
just check
```

A live run needs `OPENROUTER_API_KEY`; tests use `ScriptedClient` and do not
need network access.

Only one `ren` process may own a workspace. Stop a running server before
changing the database or running recovery tests.

## What a good change looks like

- It does one thing, and can be described in one sentence.
- It has a test that fails without it and passes with it.
- It keeps imports acyclic and the public surface small.
- It enforces new constraints in code, not only in prompts.
- It preserves `submit_report`, reviewer, wake, and single-server semantics.
- It records new human decisions in `human_interactions`.
- It keeps live activity and raw context off by default in the UI.
- It updates any documentation its change makes stale.
- It adds no dependency without a strong reason.

## Pull request checklist

- [ ] `just check` passes.
- [ ] A test covers the new behaviour or the fix.
- [ ] Durable context is recorded in its owning human-readable document.
- [ ] Changed docs are updated.
- [ ] The commit message says why, not just what.
- [ ] No secret, key, personal path, or private note is in the diff.

## Reporting a bug

Open an issue with the command you ran, what you expected, and what happened. For
a live run, include the model name and the relevant part of the output, with
anything private removed. Never paste your API key.

## Security

Report leaked credentials or a scope escape privately, not in a public issue.
