# Documentation

The repository [README](../README.md) is the summary. This index links to the
vision, workflow, architecture, configuration, and contributor guidance.

- [vision.md](vision.md): why Ren exists, goals, non-goals, principles, and
  success criteria.
- [goals.md](goals.md): the human-first board, coordinator ownership, and the
  ticket workflow.
- [architecture.md](architecture.md): current/target architecture, event model,
  coordinator/subagent protocols, context bridge, failure semantics, locking,
  and parallelism.
- [ui.md](ui.md): the wooden board, detail hierarchy, From Transcript flow,
  blockers, comments, and status updates.
- [decisions.md](decisions.md): the materialized design decisions from the
  grilling rounds.
- [configuration.md](configuration.md): `.ren/workflow.toml`,
  `.ren/COORDINATOR.md`, `.ren/tools.toml`, locking, and the database.
- [conventions.md](conventions.md): rules for Ren's code.
- [development.md](development.md): setup, checks, layout, and development steps.
- [roadmap.md](roadmap.md): current planned work.
- [runbook/code-review.md](runbook/code-review.md): how to review a change.

Outside `docs/`:

- [PLAN.md](../PLAN.md): the v2 implementation plan, grounded against the code.
- [CONTRIBUTING.md](../CONTRIBUTING.md): how to propose a change.
- [ren.html](../ren.html): the Rust ecosystem research that shaped the stack.

`concepts.md` is retained as a compatibility link to `goals.md`.
