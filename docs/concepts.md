# Concepts

The vocabulary of ren and the model behind it. The repository [README](../README.md) is the
summary; this is the detail. Terms are grouped by the part of a run they belong to.

## The run

One request goes in. A verified change and a report come out. Three roles share one loop: a
system prompt and a tool set over one bounded memory.

```mermaid
flowchart TD
    H[Human request] --> M[Main agent]
    M -->|dispatch_curator| C1[Curator: draft and certify task]
    C1 -->|certified task| M
    M -->|dispatch_actor| A[Actor: write in scope]
    A -->|report| M
    M -->|dispatch_curator| C2[Curator: verify done]
    C2 -->|verified| M
    M -->|materialize| R[Repository in human form]
```

- **Main agent**: the orchestrator. It has six tools: three memory tools (`memory_read`,
  `memory_search`, `memory_write`), two dispatches (`dispatch_curator`, `dispatch_actor`), and
  `ask_human`. It never reads, writes, or runs anything itself.
- **Curator**: a read-only run. It surveys, drafts a task, certifies readiness, verifies done,
  or drafts a materialization. Its tools are the read-only tools plus memory read and write.
  It has no bash.
- **Actor**: a writing run, scoped to one certified task and given write limits and a turn
  cap. Its tools are the
  task's grant, narrowed to a fixed ceiling, plus memory read and `report`.

These are not three agent types. They are the same loop with different prompts and tools.
Capability is tool-set membership: to take an ability from a role, remove the tool.

## Memory

- **Memory**: the in-RAM, size-capped key-value store that is an agent's whole view of the
  repository. It is not a file, and it is dropped when the run ends.
- **Entry**: one key in memory, with a kind, a value, a provenance, and a status.
- **Keys are always visible; values are read on demand.** Every prompt carries the keys its
  role may see, refreshed as memory changes; no tool returns them. A dispatch names the keys a
  sub-agent may see; the sub-agent gets a filtered key list, not a copy.

Four mechanical rules, each with a test:

| Rule | Mechanism |
|---|---|
| Value cap | `MEMORY_MAX_VALUE_CHARS` |
| Entry budgets | `MEMORY_MAX_ENTRIES`, `MEMORY_MAX_TASK_ENTRIES` |
| Deduplication | a near-duplicate must set `supersedes` |
| Provenance | every entry must say where it came from |

Status is a ladder: `proposed` → `verified` → `superseded`. Only a curator promotes an entry,
and only verified entries are materialized.

## Tasks and criteria

- **Task**: a unit of work that passed readiness. It has an intent, criteria, out-of-scope,
  tools, and limits. The Definition of Ready validates it before registration; a task that
  fails validation cannot be dispatched.
- **Criterion**: a decidable condition. There are five types:

| Type | Decided by |
|---|---|
| `command` | a command that exits as expected |
| `artifact` | a predicate over a file |
| `statement` | a judgement with a citation and an `evidence_rule` |
| `absence` | confirming something is not there |
| `budget` | a measured limit |

- **Definition of Ready (DoR)**: a curator confirms the intent is clear, every criterion is
  decidable and has an evidence rule, the criteria are enough for the intent, the toolset is
  enough and no larger, and out-of-scope is filled in above the triviality threshold.
- **Definition of Done (DoD)**: a verifying curator re-runs every command criterion from fresh
  evidence, checks every artifact predicate, judges every statement with a citation, confirms
  every absence, and measures every budget. The actor's report is never evidence.

## Materialization

- **Materialization**: writing verified memory back into the repository in human form: a
  README, a docstring, a comment, or a test. Knowledge ends in the lowest place that owns it,
  exactly once. Otherwise it is lost.
- **Triviality threshold**: the size below which ren skips the loop. A change touching at most
  one file and twenty lines, with no new dependency, is proposed as a diff through `ask_human`
  instead of a full run.
