# Vision

## Why Ren exists

Coding agents today are mostly serial and opaque. One long conversation holds
everything: the request, every file read, every failed command, every tangent.
The human watches a scrolling transcript and has little leverage over what the
agent is doing. The agent, in turn, spends most of its context remembering
instead of working.

Ren takes the opposite position:

- Work is visible as a ticket board, not a chat log.
- Humans own intent and acceptance criteria; agents own execution.
- One coordinator breaks a ticket into parallel subagent tasks.
- Every subagent returns a short, structured report, not a transcript.
- Evidence decides completion; a separate reviewer checks it.
- The workflow itself improves after every ticket through a mandatory retro.

The goal is to move faster than a single-agent coding loop by parallelizing
work, while keeping the human's view small, structured, and actionable.

## What Ren is

Ren is a local, single-user coding agent:

- One Rust binary containing an embedded Leptos/WASM board.
- A localhost server with REST for cold loads and WebSocket for live events.
- SQLite for durable board state and an append-only event log.
- A coordinator agent per ticket, subagents for work, a reviewer for evidence.
- Human-owned ticket fields (title, description, acceptance criteria, priority,
  labels), editable and auditable at any time.
- Builtin filesystem and shell tools plus project tools over MCP.
- No global server, no account, no multi-user mode.

## Motivation for the current shape

- **Cheap, fast models are good enough for parallel work.** DeepSeek through
  OpenRouter is inexpensive and fast; many small focused agents beat one large
  slow agent for well-scoped tasks.
- **The context bridge is the product.** Humans need decisions, blockers, and
  evidence. Agents need only their task, their tools, and the criteria they
  must satisfy. Neither should receive the other's full transcript by default.
- **Ren should build Ren.** The next milestone is using Ren to implement and
  improve Ren reliably, with the human steering through tickets, criteria,
  blockers, and comments.
- **Local-first is a feature.** The board, the model key, the database, and the
  tools all stay on the machine.

## Goals

1. **Human-first board.** A human can see what is happening, answer a blocker,
   comment, approve a proposal, or stop work without reading raw agent chatter.
2. **Parallel execution.** A coordinator can fan out many subagents, with
   configurable caps and a visible queue.
3. **Reliable completion.** Subagents finish only through an explicit structured
   report; prose, max turns, and timeouts are never silent success.
4. **Fast recovery.** When a subagent dies, the coordinator wakes immediately,
   inspects the failure, and continues or asks.
5. **Evidence-based done.** An independent reviewer checks every acceptance
   criterion from fresh evidence before a ticket reaches done.
6. **Durable audit.** Tickets, events, agent runs, human decisions, and proposals
   survive crashes and explain what happened.
7. **Safe local execution.** Filesystem tools are scope-guarded; writes have a
   line budget; shell access is a granted capability; project tools are
   explicit MCP servers.
8. **Continuous workflow improvement.** Every ticket ends with a blocking retro
   that turns human feedback into followups and harness changes.
9. **Human-editable tickets.** A Linear-like ticket the human can edit in place:
   title, description, acceptance criteria, priority (None/Low/Medium/High/
   Urgent), freeform label chips, and comments. Every edit is audited.

## Non-goals

- Multi-user, hosted, or team operation.
- Replacing human judgment about intent and acceptance.
- Drag-and-drop ticket movement; the coordinator owns transitions.
- Server-side rendering or hydration complexity.
- A WASM plugin ABI, an embedded scripting language, or an external
  durable-execution engine.
- Autonomous ticket creation without human involvement.
- Silent edits to ticket fields; every human edit is audited.
- Being a general chat product; the board is the primary surface.

## Principles

- **Context is a bridge, not a dump.** Show summaries and decisions; expand to
  raw detail only on request.
- **Constraints are code.** Path scope, budgets, tool allowlists, legal
  transitions, reviewer gates, and server ownership are enforced, not requested
  in prompts.
- **Evidence over claims.** A pass carries command output, file evidence, or a
  test result. Another agent's prose is not evidence.
- **Humans own the fields.** Title, description, acceptance criteria, priority,
  labels, and comments belong to the human and stay editable; the coordinator
  may edit only the description, and every edit is audited.
- **Small reports.** A subagent returns status, summary, files, commands,
  evidence, and blockers. The transcript is available on demand.
- **Fail loudly, recover fast.** A dead or stuck agent is visible; the
  coordinator is woken, not left polling.
- **One source of truth.** The event log is durable; the board is a view; the
  repository is knowledge.
- **Local and cheap by default.** DeepSeek via OpenRouter is the default fast
  model; the key stays in the environment.

## Success criteria

- Ren can take a human-written ticket, run a coordinator and parallel subagents,
  recover from a worker failure, pass an independent review, complete the retro,
  and reach done without the human reading transcripts.
- The human can create a ticket from dictated instructions, select proposed
  acceptance criteria, edit any ticket field, comment, answer blockers, and
  approve proposals from the board.
- A second `ren serve` cannot corrupt a live run.
- The board remains readable with many agents: descriptions and criteria on top,
  blockers and comments visible, status updates compact and optional.
- Ren can be used to build Ren, with the workflow improving from ticket to
  ticket.

## Status

The board, server, event log, coordinator, subagents, tools, MCP, and embedded
frontend exist. The v2 hardening work in [PLAN.md](../PLAN.md) makes completion,
wakeups, recovery, human interaction, and the UI reliable enough for the
“Ren builds Ren” milestone.
