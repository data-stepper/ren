# Goals, non-goals, and principles

What ren is for, what it refuses to be, and the principles that decide close calls.

## Goals

1. **One source of truth.** Everything ren reads or writes is also something a human reads or
   writes. Agent-only formats are not allowed.
2. **Bounded context.** Working knowledge lives in an in-RAM key-value store with hard size
   limits, and is dropped when the run ends.
3. **Verified done.** Every criterion is decidable: a command, an artifact, a statement, an
   absence, or a budget. A separate reader confirms each against fresh evidence. The actor's
   report is not proof.
4. **Mechanical limits.** Scope, bash allowlist, write budgets, turns, time, and cost are
   enforced in code. A limit that is not a mechanism is not a limit.
5. **Minimalism.** Fewest roles, tools, files, lines, and tokens. The smallest solution wins.

## Non-goals

- No agent-first files: `AGENTS.md`, `CLAUDE.md`, `SKILL.md`, `.cursor/`, memory files,
  context dumps, notes, or committed logs.
- No fourth role. Planning and verification are curator tasks; review is the human's job.
- No database, vector store, or index. Memory is a dictionary.
- No dynamic scheduler. Dependencies are static and declared up front.
- No web UI, TUI, daemon, or HTTP API. The CLI is the only interface.
- No work across repositories. No auto-commit, merge, or push.
- No per-role models or routing. One model serves every role.
- No frameworks. One runtime dependency (`httpx`); the rest is the standard library.

## Design principles

1. **Roles, not agent types.** Main, curator, and actor run the same loop with different
   prompts and tools. There is no second loop and no role class.
2. **Capability is tool-set membership.** To remove an ability from a role, remove the tool.
   Then check every path, command, and write with the scope guard.
3. **The main agent cannot touch the environment.** It has six tools: three memory tools, two
   dispatches, and `ask_human`. It never reads, writes, or runs anything.
4. **Pass context by key, not by value.** A dispatch names the memory keys it may see and gets
   a filtered view, not a copy.
5. **Keys are visible; values are read on demand.** The key list is injected into every prompt
   and kept current; it is the table of contents.
6. **Enforce the shape of an action.** Requiring an explicit path argument is what turns "stay
   in scope" into a guarantee.
7. **Fail, don't loop.** An unsatisfiable criterion returns a blocker with a hypothesis. A
   criterion is retried at most twice before it escalates.
8. **Knowledge materializes.** What a run learns is written into the repository in human form,
   in the lowest place that owns it, exactly once. Otherwise it is lost.
9. **Out-of-scope is explicit.** Non-trivial tasks name what they are not doing.
10. **Smaller wins.** When two designs are equally good, take the smaller one.
11. **Observable.** Every run leaves a trace: what ran, what it cost, and what was refused.

## Contracts

**Definition of Ready.** A curator confirms that the intent is clear, every criterion is
decidable and has an evidence rule, the criteria are enough for the intent, the toolset is
enough and no larger, and out-of-scope is filled in above the triviality threshold.

**Definition of Done.** A verifying curator re-runs every command criterion from fresh
evidence, checks every artifact predicate, judges every statement with a citation, confirms
every absence, and measures every budget. The actor's report is never evidence.

**Triviality threshold.** A change touching at most one file and twenty lines, with no new
dependency, can skip the loop: ren proposes a diff through `ask_human`.
