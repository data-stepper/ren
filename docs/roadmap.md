# Roadmap

The durable plan is [PLAN.md](../PLAN.md); this file is the short roadmap.

## Now: v2 reliability

1. **Explicit completion.** `submit_report`, no prose/max-turns success, reviewer
   evidence, review/done gates.
2. **Event-driven coordinator.** Wake on terminal states, compact `wait`,
   persisted running/waiting, stuck detection.
3. **Safe recovery.** Workspace lock, refuse a second server, bind before
   recovery, requeue only under the lock.
4. **Stream resilience.** Retry the whole stream, idle timeout, delta reset,
   cancellation races.
5. **Parallelism.** Per-ticket subagent queue, global request cap, 429 backoff.

## Now: human workflow and UI

1. **From Transcript.** Paste a transcript, propose 3–6 short ACs, select/edit/
   discard, lock on create.
2. **Human interactions.** Structured log plus events for every decision.
3. **Comments.** Latest-first thread and composer.
4. **Blockers.** One-click questions, followups, and harness approvals.
5. **Wooden redesign.** Dark walnut and cream, boxy, compact detail hierarchy,
   live activity off by default.

## Later

- Worktree mode per ticket.
- Harness-change application subagent after approval.
- zstd artifacts and server-side Markdown rendering.
- Sandboxing (Landlock/seccomp on Linux; an honest macOS story).
- Richer metrics from human interactions and retros.

## Deliberately not planned

Drag-and-drop, SSR/hydration, WASM plugin ABI, embedded scripting, external
durable-execution engine, multi-user mode, hosted observability, and autonomous
ticket creation.
