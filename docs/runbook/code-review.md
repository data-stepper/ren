# Code review runbook

The procedure for reviewing any change in this repository. A review is a check against the
[conventions](../conventions.md), [goals](../goals.md), and [development](../development.md)
documents, not a matter of taste. Follow the steps in order. Every review ends with the report
in [Output](#output).

## Before you start

- Read the change, the issue it closes, and any docs it touches.
- Know the intended behaviour. If you cannot state what the change does in one sentence, ask
  first; do not review a change you cannot describe.

## Steps

1. **Run the gates.** Run `pixi run all-checks`. Confirm lint, formatting, types, and tests
   all pass. A failed gate is blocking; stop and report.
2. **Check the test.** Confirm a test fails without the change and passes with it. Confirm the
   test rules in [conventions § Testing](../conventions.md#testing): one test file per module,
   injected model, explicit `root`, literal right-hand side.
3. **Check scope.** Confirm the change does one thing and can be described in one sentence. If
   it cannot, ask for a split.
4. **Check capability and limits.** For anything that reads, writes, or runs: every path goes
   through the scope guard, bash is deny-by-default, and write budgets are checked before a
   write lands. A limit that is not a mechanism is not a limit ([goals § 4](../goals.md#goals)).
5. **Check typing and style.** `Any`, `typing.List`/`Optional`/`Union`, missing `-> None`, and
   relative imports are blocking ([conventions § Typing](../conventions.md#typing)).
6. **Check the non-goals.** No agent-first file, no fourth role, no database or index, no new
   runtime dependency, no per-role model ([goals § Non-goals](../goals.md#non-goals)). Reject
   an abstraction with one caller, a class where a function will do, or a config option with
   one value.
7. **Check the docs.** Confirm any rule or behaviour the change makes stale is updated in the
   same change. Confirm the change adds no duplicate source of truth.
8. **Check for secrets and private data.** No key, token, personal path, or private note in the
   diff.
9. **Write the report.** Use the format below. Be specific: cite `path:line` and the rule.

## Output

Post exactly this shape. Omit a section only when it is empty.

```markdown
# Review: <title>

**Verdict:** approve | request changes | comment

<One sentence: what the change does and whether it is sound.>

## Blocking

- `<path>:<line>` — <rule or gate> — <what to do instead>.

## Non-blocking

- `<path>:<line>` — <observation>.

## Checked

- [ ] `pixi run all-checks` passes.
- [ ] A test covers the change.
- [ ] Scope is a single change.
- [ ] Capability, scope guard, and budgets are enforced where relevant.
- [ ] Conventions (typing, errors, logging, naming) hold.
- [ ] No non-goal or single-use abstraction.
- [ ] Docs updated, no duplicate source of truth.
- [ ] No secret or private data.
```

- **approve**: no blocking items; the change may land as is.
- **request changes**: at least one blocking item; the change must not land until resolved.
- **comment**: no blocking items, but questions or non-blocking notes need an answer first.

## Rules of the review

- Report every blocking item, even if you also approve the direction.
- Critique the change, not the person.
- A rule you cannot cite is an opinion; mark it non-blocking.
- Do not fix the change in review. Ask, and review the fix.
