# Development

How ren is built and how changes land. Code rules are in [conventions.md](conventions.md);
the design contract is in [concepts.md](concepts.md) and [goals.md](goals.md).

## Set up

```bash
pixi install
```

The environment installs ren itself in editable mode, so `pixi shell` then `ren` runs the
CLI (also available as `pixi run ren`). A live run needs `OPENROUTER_API_KEY`. Tests do not;
they fake every model call.

## Gates

A change lands only when all three checks pass:

| Command | Checks |
|---|---|
| `pixi run lint` | style and import order (line length 80) |
| `pixi run typecheck` | types |
| `pixi run test` | behaviour |

`pixi run all-checks` runs all three. Run `pixi run format` before finishing. CI checks
formatting but does not apply it.

## Python versions

ren supports Python 3.12, 3.13, 3.14, and 3.15. The pixi environments `py312`–`py315`
correspond to those versions. `pixi run test-all` runs the suite on every supported version.

## Testing

- One test file per module: `tests/test_<module>.py`. No `tests/__init__.py`.
- **Inject the model. Never call it.** Pass a fake `chat=` callable to `run_agent` and assert
  on the messages and return values. No network, no API key, no mocking library.
- Pass `root=tmp_path` to anything that touches the filesystem.
- A few sharp tests are better than broad shallow coverage.

## Making a change

1. **Open an issue first for anything non-trivial.** Agree on the shape before writing code.
2. **Keep it small.** One logical change per branch. If it can't be explained in a sentence,
   split it.
3. **Change code and docs together.** If a rule changes, update `conventions.md`. If behaviour
   changes, update the design contract. Stale docs are bugs.
4. **Run the checks.** All three in [Gates](#gates) must pass.
5. **Write the commit and pull request for a human.** Say what changed and why, not which
   files moved.

## Design changes

`docs/concepts.md` and `docs/goals.md` are the contract: goals, roles, contracts, and
acceptance criteria. Update them first when a behaviour change contradicts them.

Prefer deletion to addition. The runtime dependency list is `httpx` and nothing else; a
proposal that adds one must justify it.
