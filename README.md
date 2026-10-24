# ren

A coding agent for humans.

`ren` does one request at a time. A **main agent** plans and dispatches but never touches
files. **Curators** read and verify. **Actors** write, only inside the scope they are given.
Anything ren learns is written back into your repository as READMEs, docstrings, comments, and
tests, never into an agent-only file.

## Why

Most coding agents keep their own notes in files like `AGENTS.md`, `SKILL.md`, or a memory
dump. People rarely read those files, so the code ends up describing itself twice, and
the two descriptions drift apart. `ren` has no such files. Its working memory lives in RAM
during a run and is thrown away at the end.

## Status

Early. `ren` is at v0.0.1, so the command line and memory format may still change. Small
patches are welcome.

## What it does not do

- No `AGENTS.md`, `CLAUDE.md`, `SKILL.md`, `.cursor/`, or note files.
- No database, vector store, index, web UI, or daemon.
- No commits, merges, or pushes. It leaves the working tree and a report.
- No work across repositories, and no goals beyond the current request.
- No runtime dependency other than `httpx`.

## Install

```bash
pip install ren-agent
```

The distribution is `ren-agent`. It installs the `ren` command.

## Run

```bash
ren                     # interactive chat
ren "add a --json flag" # one request
```

In the chat, `/keys` shows the agent's window, `/clear` forgets the transcript but keeps
memory, and `/q` quits.

A real run needs `OPENROUTER_API_KEY`. Tests are offline; every model call is faked.

## Documentation

Full documentation is in [`docs/`](docs/README.md). To build from source and run the tests,
see [`docs/development.md`](docs/development.md).

## Concepts

The vocabulary and the model behind ren are in [`docs/concepts.md`](docs/concepts.md).

## License

Apache-2.0. See `LICENSE`.
