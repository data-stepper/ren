# Code review runbook

The procedure for reviewing any change. A review checks the
[conventions](../conventions.md), [goals](../goals.md),
[architecture](../architecture.md), and [development](../development.md)
documents, not a matter of taste.

## Before you start

- Read the change, the issue it closes, and any docs it touches.
- Know the intended behaviour. If you cannot state what the change does in one
  sentence, ask first.

## Steps

1. **Run the gates.** `just check` must pass: formatting, clippy with `-D
   warnings`, and tests. A failed gate is blocking.
2. **Check the test.** Confirm a test fails without the change and passes with
   it. Tests use `ScriptedClient`, temp directories, and no network.
3. **Check scope.** Confirm the change does one thing and can be described in
   one sentence. If not, ask for a split.
4. **Check capability and limits.** Every path goes through `Scope`. Writes
   check the changed-line budget. `bash` is a granted capability with an
   optional allowlist. Legal ticket transitions are enforced in the coordinator.
5. **Check the protocol.** Subagents finish only through `submit_report`.
   Prose-only turns, max turns, and timeouts are failures. Review and done
   require a passing reviewer report. The coordinator is woken on terminal
   states and `wait` returns a compact summary.
6. **Check ownership.** The coordinator remains unable to edit files or run
   commands. Subagents cannot spawn or talk to the human. ACs are human-owned and audited; the coordinator must not edit them. A second server cannot requeue live work.
7. **Check the human surface.** New decisions are recorded in
   `human_interactions`; comments are latest-first; live activity is off by
   default; raw JSON and full transcripts are opt-in.
8. **Check the docs.** Update anything the change makes stale and keep one
   source of truth per fact.
9. **Check for secrets.** No key, token, personal path, or private note.
10. **Write the report.** Cite `path:line` and the rule.

## Output

```markdown
# Review: <title>

**Verdict:** approve | request changes | comment

<One sentence: what the change does and whether it is sound.>

## Blocking

- `<path>:<line>` — <rule or gate> — <what to do instead>.

## Non-blocking

- `<path>:<line>` — <observation>.

## Checked

- [ ] `just check` passes.
- [ ] A test covers the change.
- [ ] Scope is a single change.
- [ ] Scope guard, budget, bash policy, and transitions are enforced.
- [ ] submit_report / reviewer / wake semantics hold.
- [ ] Coordinator/subagent capability boundaries hold.
- [ ] Single-server lock and recovery order hold.
- [ ] Human interactions recorded; UI context defaults respected.
- [ ] Docs updated, no duplicate source of truth.
- [ ] No secret or private data.
```

- **approve**: no blocking items.
- **request changes**: at least one blocking item.
- **comment**: no blocking items, but a question or note needs an answer.

## Rules of the review

- Report every blocking item, even if you approve the direction.
- Critique the change, not the person.
- A rule you cannot cite is an opinion; mark it non-blocking.
- Do not fix the change in review. Ask, and review the fix.
