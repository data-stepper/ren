# Conventions

Rules for all code in this repository. If code and this document disagree, fix one in the same
change.

## Layout

- Source lives in `src/`, tests in `tests/`.
- One module, one concern.
- Imports form an acyclic, layered graph. A lower layer never imports a higher one.
- Every module opens with a short two-line docstring that names its responsibility.
- All imports are absolute, i.e. `from ren import ...`

## Naming

- `snake_case` for modules, functions, and variables. `CapWords` for classes.
- Public functions are verbs. Private helpers start with `_`.
- Constants are `UPPER_SNAKE`. Exceptions are `CapWords` ending in `Error`.
- Test names describe behaviour, not the function under test.
- Every test has one assertion and the test's name makes it obvious what is being asserted

## Typing

- Annotate every signature, including `-> None`.
- Use builtin generics (`list[str]`) and PEP 604 unions (`str | None`), never `typing.List`,
  `Optional`, or `Union`.
- Never use `Any`, this repo is strongly typed python
- Optional context parameters are keyword-only.

## Errors

Pick by who needs to see the error:

- Raise for mistakes a human must fix: bad configuration, illegal state, exhausted budget.
- Error messages contain *helpful* hints to the correct solution.
- Return an `"error: ..."` string for mistakes the model caused or must react to. The loop is
  the boundary that catches and stringifies them.
- The CLI catches expected top-level errors and prints one line.

## Logging

- Product output is plain `print`.
- TODO: decide how ren should do diagnostics/logging. It is out of scope for now.
  When we pick a design, keep it to one helper, never let it break a run, and never
  put secrets in a record.

## CLI

- The command line exposes only user-facing actions. Internal contract schemas and other
  plumbing stay hidden from users.

## Tools

- Every filesystem path goes through the scope guard first.
- Bash is deny-by-default.
- Check write budgets before a write lands.
- Capability is tool-set membership: to take an ability from a role, remove the tool.

## Prompts

- Prompts are string builders with no logic beyond interpolation.
- Interpolate only data the role may see.
- Keep them short. Rules that matter are enforced in code.

## Memory

- The store is the only place run knowledge lives. It is never written to the repository.
- Every mechanical rule has a test.
- Status is a ladder: `proposed`, then `verified`, then `superseded`.

## Tasks

- Validate a task before dispatch.
- The criterion grammar is fixed and small.
- A `pass` verdict must carry evidence.

## Testing

- One test file per module, named `test_<module>.py`.
- Tests are grouped in classes, use pytest best-practices.
- Inject the model. Never call the network.
- Pass an explicit `root` to anything that touches the filesystem.
- Plain `assert`.
- Assertions' right-hand-side must always be a literal, never a variable.
- Multi-line strings are preferred for readability.

## Configuration

- The environment is read in one module, nowhere else.
- Paths derive from an explicit workspace root, never the process cwd.
- One runtime dependency: `httpx`.

## Gates

- `pixi run all-checks`, which includes ruff linting, format checking, type checking with `ty`, and all tests passing
- `pixi run test-all` runs the suite on Python 3.12, 3.13, 3.14, and 3.15.
- `pixi` tasks are being correctly chained and made proper use of.

## Documentation

- Write plainly and short. Cut filler, hedging, and any sentence that restates its heading.
- Documentation *makes good use of* the domain langauge from this project.
- Every piece of information has exactly *one source of truth*.
- Prefer concrete paths and symbol names over abstract description.
- The same rules apply to docstrings and comments.
- When you change a convention, update this document in the same change.
