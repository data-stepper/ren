# Architecture

This document describes the durable shape of Ren. It separates what exists
today from the v2 changes in [PLAN.md](../PLAN.md).

## Shape

```
Chrome ──WebSocket (live) + REST (cold loads)── axum
                                                   │
                                     coordinator task per ticket
                                                   │
                    ┌──────────────────────────────┼──────────────────────────────┐
                    ▼                              ▼                              ▼
             worker subagent                worker subagent                 reviewer subagent
             (explicit tools)               (explicit tools)                (read + bash)
                    │
                    └── builtin tools in-process; bash and MCP as child processes
                                                   │
                                      SQLite: tickets, events, agents,
                                      questions, proposals, human interactions
```

Crates:

- `crates/ren-types` — wasm-safe DTOs, enums, wire messages, config shapes.
- `crates/ren` — native server, store, agent runtime, tools, CLI.
- `crates/ren-web` — Leptos CSR board, built by trunk and embedded with
  `rust-embed`.

## Current implementation map

- Single binary and server: `crates/ren/src/server/mod.rs:43-72` binds the
  listener, writes `.ren/server.json`, and serves REST plus `/ws`.
- CLI startup and recovery: `crates/ren/src/cli.rs:134-157` opens the store,
  fails stale agents, requeues all `working` tickets, and starts coordinators.
- Store: `crates/ren/src/store/mod.rs` owns SQLite, migrations, tickets, events,
  agents, questions, and proposals.
- LLM transport: `crates/ren/src/llm/openrouter.rs` streams OpenRouter SSE;
  `crates/ren/src/llm/framer.rs` is byte-level and UTF-8 safe.
- Coordinator: `crates/ren/src/agent/coordinator.rs` owns the coordinator tool
  surface, ticket transitions, questions, wait, retro checks, and finish.
- Subagents: `crates/ren/src/agent/subagent.rs` runs one delegated task with an
  explicit tool allowlist and records a report.
- Runtime: `crates/ren/src/agent/mod.rs` owns the store, client, event broadcast,
  tool registry, agent handles, question waiters, and ticket permits.
- Tools: `crates/ren/src/tools/` contains builtin fs tools, the scope guard and
  line budget, bash, and the MCP stdio client.
- Frontend: `crates/ren-web/src/main.rs` and `style.css`.

## Board and event model

SQLite stores:

- `tickets` — current view: title, description, acceptance criteria, priority
  (None/Low/Medium/High/Urgent), labels (freeform chips), status, phase, lease,
  timestamps.
- `ticket_events` — append-only record of lifecycle, comments, agent messages,
  tool calls/results, timers, verdicts, and proposals.
- `agent_runs` — coordinator/worker/reviewer runs, task, prompt, model, tools,
  status, and structured report.
- `questions` — blocking human questions and answers.
- `followup_proposals`, `harness_change_proposals` — proposals awaiting human
  action.
- `human_interactions` — every human action (create, field edits, comments,
  answers, stops, reopens, approvals) with before/after state.

Token deltas are live-only and are not persisted. Messages, tool results,
verdicts, and human decisions are persisted.

The WebSocket is a notification channel, not the source of truth. A slow or
reconnecting client refetches the board and replays events from the last event
id.

## Ticket lifecycle

```
inbox → working → review → done
          │         │
          └─────────┴──► blocked ──answer/decision──► working/review
```

Humans create tickets, edit any ticket field, comment, answer questions, stop,
reopen, and approve proposals. The coordinator is the only agent that moves a
ticket. Subagents never move tickets.

Acceptance criteria are human-owned and editable at any time with audit; any AC
change is recorded with before/after state and emitted as an event. The New
Ticket flow may propose criteria from a pasted transcript, but the human selects,
edits, or discards them. The coordinator may edit the description through its own
tool but cannot edit ACs, priority, or labels. Humans may also comment at any
time; comments are latest-first.

## Coordinator protocol

The coordinator can only:

- talk to the human: `ask_user`, `comment_ticket`, `edit_ticket_description`;
- orchestrate subagents: `spawn_subagent`, `list_subagents`,
  `subagent_status`, `subagent_context`, `kill_subagent`;
- wait: `wait`;
- move/finish: `move_ticket`, `finish_ticket`;
- propose: `propose_followup`, `propose_harness_change`;
- inspect human feedback (planned): `human_feedback`.

It has no filesystem, shell, or read tools. It sees subagent reports and bounded
context, not raw repository access.

The coordinator is woken by subagent terminal states. `wait` returns a compact
summary of what changed, running/queued counts, and elapsed times; it does not
dump full transcripts. The coordinator decides whether to retry, reassign, or
ask the human.

`move_ticket` to `review` and `finish_ticket` require a passing reviewer report.
`finish_ticket` also requires the blocking retro question and answer.

## Subagent protocol

A subagent is spawned with:

- an inline task and system prompt;
- an explicit tool allowlist (builtin and MCP tools);
- a model, normally the fast subagent model;
- a ticket, a parent coordinator, and a wall-clock limit.

Subagents cannot spawn subagents and cannot talk to the human. They are
scratchpads for focused work.

Completion is explicit: `submit_report { status, summary, files_changed,
commands, evidence, blockers }`. A prose-only turn is nudged and then fails. Max
turns, timeouts, stream failures, and missing reports are failures with a
reason, never silent success.

Subagents are queued when parallelism limits are full. Status is visible as
`queued`, `running`, `waiting`, `completed`, `failed`, or `killed`.

## Reviewer protocol

The reviewer is an independent subagent with read/search tools and `bash` for
running checks, never write tools. It returns per-criterion evidence:

```
status: done | failed
criteria: [{ id, pass, evidence }]
summary, blockers
```

The coordinator acts on the verdict; it does not substitute its own claim for
evidence.

## Human interaction and context bridge

The human surface is intentionally small:

- Description, acceptance criteria, priority, and labels at the top, with
  property badges on the board and detail view.
- Edit mode: title, description, priority, labels, and AC rows, all editable by
  the human.
- Blockers: every pending proposal or question with one-click actions.
- Comments: human and coordinator, latest first, with a composer.
- Status updates: compact agent rows, expandable; live token output off by
  default.

Every human action is recorded in `human_interactions` and emitted as an event:
create, transcript used, criterion accepted/rejected/edited/discarded, title,
description, priority, and label edits (`TicketEdited`), comments (`Comment`),
answers, stop/reopen, followup adds, and approvals.
The coordinator reads a compact recent history during retros.

Agents receive task-scoped context: their prompt, their task, their tools, the
ticket criteria, and bounded results. They do not receive the full human
history or other agents' transcripts unless the coordinator explicitly passes a
summary.

## Failure semantics

- **Stream failure:** retry the whole response, with an idle timeout and a delta
  reset for the UI.
- **Prose-only turn:** nudge once, then fail with `no_report`.
- **Max turns/timeout:** fail with a reason; the coordinator is notified.
- **Killed:** cancellation races the model call and tool batch; child processes
  are killed.
- **Stuck:** `subagent_status` marks an agent stuck after a threshold; the
  coordinator can inspect and kill it.
- **Coordinator crash:** on restart under the server lock, stale agents are
  failed and `working` tickets are requeued.
- **Client disconnect:** the WebSocket replays events and refetches the board.

## Single-server ownership

Ren is local and single-user, so one process must own a workspace:

- Acquire `.ren/server.lock` before opening the database.
- A second `ren serve` refuses with the existing URL and exits non-zero.
- Bind the port before recovery.
- Only under the lock: fail stale agents and requeue orphaned `working` tickets.
- Write `.ren/server.json` atomically after binding; remove it on graceful exit.

This prevents the exact failure seen in the first live run, where a smoke-test
server requeued a live ticket and spawned a duplicate coordinator.

## Parallelism

- One coordinator per ticket, limited by `max_concurrent_tickets`.
- Many subagents per ticket, limited by `max_parallel_subagents` (default 8).
- A global model-request semaphore (`max_parallel_requests`, default 16).
- Extra subagents queue; 429/5xx responses back off with jitter.
- The coordinator sees queue/running/terminal state and decides what to do.

## Tools and safety

- Every filesystem path goes through the scope guard.
- Writes check the changed-line budget before landing.
- `bash` is a granted capability with an optional prefix allowlist.
- Project tools are MCP stdio servers listed in `.ren/tools.toml`; only tools
  named in a subagent's spawn call are exposed.
- The API key comes from the environment only.

## Current gaps (addressed by PLAN.md)

- Text-only completion and max-turns success.
- No `submit_report`.
- Coordinator status not persisted as running/waiting.
- Sleep-based `wait`, no wake on failure.
- No stream retry or idle timeout.
- No single-server lock; startup requeues unconditionally.
- No subagent queue/global request cap.
- UI shows too much context; no comments; no From Transcript; no human
  interaction log.
- No structured reviewer gate for review/done.
