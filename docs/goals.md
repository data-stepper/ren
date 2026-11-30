# Goals

Ren is a human-first kanban board with one coordinator agent per ticket. Humans
own intent and acceptance criteria. The coordinator owns progress and is the
only agent that moves a ticket.

```mermaid
flowchart TD
    A[Human creates a ticket] --> B[Optional: From Transcript proposes 3-6 short ACs]
    B --> C[Human selects, edits, or discards ACs]
    C --> D[Create ticket: status Inbox]
    D --> E[Coordinator claims: Working]
    E --> F[Coordinator spawns subagents with explicit tools]
    F --> G[Subagents work and call submit_report]
    G --> H{Terminal state?}
    H -- Worker failed/exhausted --> I[Coordinator wakes, inspects, decides]
    I --> F
    H -- Work complete --> J[Independent reviewer checks every AC]
    J -- Fail --> F
    J -- Pass --> K[Move to Review]
    K --> L[Blocking retro: ask the human how to improve the harness]
    L --> M[Propose followups and harness changes]
    M --> N[Move to Done]
    N --> O[Human one-click adds followups]
```

## Rules

- **Humans own every ticket field.** The human owns title, description,
  acceptance criteria, priority, and labels, and can edit any of them at any
  time. The New Ticket flow may propose ACs from a pasted transcript, but the
  human selects, edits, or discards them. The coordinator may edit the
  description through its own tool but cannot edit ACs, priority, or labels.
- **AC edits are audited.** Acceptance criteria are human-editable rather than
  locked at creation; every edit is recorded with before/after state. There are
  no silent edits.
- **Humans comment freely.** A human can comment on a ticket at any time;
  comments are shown latest-first alongside coordinator comments.
- **Only the coordinator moves tickets.** Humans create, edit, comment, answer,
  stop, reopen, and approve. Subagents never move tickets.
- **The coordinator cannot touch the repository.** It talks to the human and to
  subagents. Workers hold filesystem and shell tools.
- **Subagents cannot spawn subagents and cannot talk to the human.** They finish
  only through an explicit structured `submit_report`.
- **Prose is not completion.** Text-only turns, max turns, and timeouts are
  failures with a reason; only a valid report is success.
- **The coordinator wakes on terminal states.** It does not wait forever for a
  dead or stuck worker; it inspects the context and decides.
- **Verification is independent.** A reviewer subagent checks every criterion
  from fresh evidence. A pass must carry evidence. Review and done require a
  passing reviewer report.
- **The retro is mandatory.** After review passes, the coordinator asks the
  human how to make the workflow faster, safer, smarter, or more accurate. It
  proposes followups and harness changes; an approved change is applied by a
  write-enabled subagent.
- **All human decisions are recorded.** Acceptance decisions, title,
  description, priority, label, and AC edits, comments, answers, stops, reopens,
  and approvals become `human_interactions` and events (`TicketEdited`,
  `Comment`), available to the coordinator's retros.
- **Constraints are code.** Path scope, the changed-line budget, bash policy,
  tool allowlists, timers, legal transitions, reviewer gates, and server
  ownership are enforced by the engine, not requested in a prompt.
- **One server owns a workspace.** A second `ren serve` refuses with the
  existing URL; it never requeues live work.
- **Fail loudly.** A stuck agent is visible and killable; a failed verification
  reopens work; an exhausted budget or dead worker blocks or wakes the
  coordinator instead of disappearing.

## Ready and done

A ticket is ready when the human has at least one acceptance criterion.
It is done when the reviewer confirms every criterion with evidence, the
blocking retro is complete, and the coordinator moves it to done.

## Human surface

- Title, description, and ACs at the top, with priority and label badges; an
  Edit mode exposes every field.
- Blockers: every pending proposal or question, one-click where possible.
- Comments: latest first, with a composer.
- Status updates: compact per-agent rows, expandable; live activity off by
  default.
- The board must remain readable with many agents running in parallel.
