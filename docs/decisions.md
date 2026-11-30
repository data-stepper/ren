# Decisions

Materialized decisions from the design and grilling rounds on 2026-11-30.
“Current” means implemented; “planned” means specified in [PLAN.md](../PLAN.md).

## Stack and product

| Decision | Choice | Notes |
|---|---|---|
| Language | Everything Rust | Python package removed; Rust is the only implementation. |
| Frontend | Leptos CSR + trunk | Client-rendered, embedded into the binary; no SSR. |
| Delivery | One binary | `rust-embed` serves the WASM board; localhost only. |
| Board first | Kanban board is the primary surface | Agents and CLI support it; Chrome is the control surface. |
| Database | `.ren/ren.db` per workspace | SQLite WAL; bundled SQLite in the binary. |
| Users | Single local user | No global server, no multi-user, no accounts. |
| Models | DeepSeek via OpenRouter by default | Cheap/fast model family; configurable per role. |
| Transport | WebSocket live + REST cold loads | One active web client; event replay and board refetch on reconnect. |

## Agents

| Decision | Choice | Notes |
|---|---|---|
| Agent location | In the backend process | Only tool calls spawn child processes (bash, MCP). |
| Ticket ownership | Coordinator owns transitions | Humans and subagents never move tickets. |
| Coordinator capabilities | Human + subagent communication only | No filesystem, read, write, or bash tools. |
| Coordinator timers | 10 s default, max 120 s | Wake early on subagent terminal states. |
| Subagents | Inline task + prompt + explicit tool allowlist | Cannot spawn subagents and cannot talk to the human. |
| Reviewer | Independent subagent | Read/search + bash; no writes; checks every AC from fresh evidence. |
| Completion | Explicit `submit_report` | Prose-only turns and max-turns are not success. |
| Worker failure | Wake coordinator; coordinator decides | No automatic replacement; it inspects context and retries/reassigns/asks. |
| Parallelism | Configurable caps + queue | Per-ticket subagents and global model requests; extra agents queue. |
| Followups | Coordinator proposes, human adds | One-click add from the board. |
| Ticket creation | Humans only | Agents may propose followups, not create work autonomously. |
| Retro | Blocking before done | Human answers improvement questions; approved harness changes applied by a subagent. |

## Acceptance criteria and human interaction

| Decision | Choice | Notes |
|---|---|---|
| AC ownership | Human-owned | Editable at any time with audit; coordinator cannot edit ACs. |
| From Transcript | New Ticket flow only | Paste a long transcript; drafter proposes 3–6 ACs, each under 10 words. |
| AC selection | Check, edit, discard, or add custom | Human is happy before creating; decisions are audited. |
| AC decisions mid-ticket | Human edits, audited | ACs are human-editable; every change is recorded with before/after state. No silent edits. |
| Comments | Human + coordinator, latest first | Composer at the top; comments are also recorded as interactions. |
| Human log | `human_interactions` table + events | Every decision with before/after state; used by retros. |
| Blockers | All pending proposals on an active ticket | Questions, followups, harness changes, and future amendments. |
| Detail hierarchy | Edit mode, fields, blockers, comments, status | Title/description/priority/labels/ACs editable; status updates compact and expandable; live activity off by default. |

## Human ticket editing

| Decision | Choice | Notes |
|---|---|---|
| Field ownership | Humans own all ticket fields | Title, description, acceptance criteria, priority, and labels can be edited at any time. |
| Priority | None/Low/Medium/High/Urgent | Shown as a property badge on board and detail. |
| Labels | Freeform chips | No fixed taxonomy; shown as badges. |
| ACs | Human-editable with audit | Supersedes the earlier “ACs locked at creation”; the coordinator still cannot edit ACs. |
| Comments | Human comments, latest first | A composer on the detail view; recorded as `Comment` events. |
| Coordinator | Description only | May edit the description via its own tool; cannot edit ACs, priority, or labels. |
| Audit | `human_interactions` + events | Every human edit and comment is recorded with before/after state and emitted as `TicketEdited` or `Comment`. |

## Visual design

| Decision | Choice | Notes |
|---|---|---|
| Theme | Dark walnut + cream + brass | Boxy, subtle CSS-only grain, square corners, bevels, no blur. |
| Previous theme | Dark ink + Chinese motifs | Chosen in the first live run; superseded. |
| Board cards | Compact planks | Title, status/phase, AC count, agent count, small live dot. |
| Context | Summary first, detail on demand | No full reports or raw JSON by default. |

## Runtime and recovery

| Decision | Choice | Notes |
|---|---|---|
| Single server | OS workspace lock | A second `ren serve` refuses with the existing URL. |
| Startup recovery | Under the lock, after bind | Fail stale agents; requeue orphaned `working` tickets. |
| Coordinator status | Persist running/waiting | Touch `updated_at` each turn; never leave `starting`. |
| Stream resilience | Retry the whole stream | Safe because tools run after completion. |
| Stream timeouts | Connect 30 s, per-chunk idle 120 s, total cap 30 min | Fixes the 120 s whole-request timeout that killed slow-but-alive streams. |
| Stream retry/reset | Backoff + `DeltaReset` | Retry transport errors for the whole stream; reset live deltas before retrying; report the full error chain. |
| Cancellation | Race model and tool batches | Kills take effect immediately; child processes die with the future. |
| Events | Turn-level persisted | Token deltas are live-only; decisions and evidence persist. |

## Lessons from the first live run

- A worker failed with `reading OpenRouter response stream`; mid-stream errors
  were not retried. Workers 3 and 10 both showed ~120 s gaps between chunks, which
  the single 120 s whole-request timeout treated as failure. The fix: 30 s
  connect, 120 s per-chunk idle, 30 min total cap, whole-stream retry with
  `DeltaReset`, and a full error chain.
- Workers and a reviewer were marked `completed` after prose or max turns; the
  loop had no explicit completion protocol.
- The coordinator stayed `starting` in the database while it was running.
- A second server (a smoke test) started in the same workspace, requeued the
  live ticket, and spawned a duplicate coordinator.
- The board and the model calls worked; the `ask_user` question and answer were
  recorded; Ren edited and built Ren.
- The UI showed too much context and used a theme the human did not want.

## Explicit non-goals

Multi-user/hosted operation, drag-and-drop, SSR/hydration, WASM plugin ABI,
embedded scripting, external durable execution, autonomous ticket creation,
silent/unaudited ticket edits, and replacing human intent or judgment.
