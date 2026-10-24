# Contributing to ren

How to set up, what a good change looks like, and how to get it reviewed.

## Ground rules

- **Human-first artifacts only.** No `AGENTS.md`, `CLAUDE.md`, `SKILL.md`, `.cursor/`, memory
  files, or notes. A change that adds one is rejected.
- **Minimalism wins.** Fewest roles, tools, files, lines, and tokens. Delete before you add.
- **One runtime dependency.** `httpx`; everything else is the standard library.
- **Limits are code.** If a rule matters, it is a mechanism with a test, not a sentence in a
  prompt.
- **Be kind.** Critique the change, not the person.

## Before you start

Read, in order:

1. `README.md`: what ren is.
2. `docs/concepts.md`: the vocabulary and the model.
3. `docs/goals.md`: what it is for and what it refuses to be.
4. `docs/conventions.md`: the rules for the code.
5. `docs/development.md`: how development is organized.

For a non-trivial change, open an issue and agree on the approach first. ren is opinionated,
and a short conversation avoids a large rewrite.

## Set up

```bash
pixi install
```

`pixi shell` puts the editable `ren` command on PATH, so `ren` runs the CLI from inside the
environment. Run the checks before opening a pull request:

```bash
pixi run all-checks
```

A live run needs `OPENROUTER_API_KEY`; tests do not.

## What a good change looks like

- It does one thing, and can be described in one sentence.
- It has a test that fails without it and passes with it.
- It keeps imports acyclic and the public surface small.
- It updates any documentation its change makes stale.
- It adds no runtime dependency without a strong reason.

ren rejects these even though they are common: an abstraction with one caller, a class where a
function will do, a config option with one value, a helper used once.

## Pull request checklist

- [ ] `pixi run all-checks` passes.
- [ ] A test covers the new behaviour or the fix.
- [ ] No agent-first file is added.
- [ ] Changed docs are updated.
- [ ] The commit message says why, not just what.
- [ ] No secret, key, personal path, or private note is in the diff.

## Reporting a bug

Open an issue with the command you ran, what you expected, and what happened. For a live run,
include the model name and the relevant part of the output, with anything private removed.
Never paste your API key.

## Security

Report leaked credentials or a scope escape privately, not in a public issue.
