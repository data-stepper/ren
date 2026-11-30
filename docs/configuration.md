# Configuration

Ren reads three project files from `.ren/`. Missing files are created with
defaults on first run. Precedence for `workflow.toml`: built-in defaults <
`~/.config/ren/workflow.toml` < `.ren/workflow.toml` < `REN_*` environment.

Fields marked **planned** are specified in [PLAN.md](../PLAN.md) and are not
wired into the current binary yet.

## `.ren/workflow.toml`

```toml
schema_version = 1

[server]
host = "127.0.0.1"
port = 0                 # 0 picks a free port
open_browser = true

[workspace]
mode = "shared"          # "shared" or "worktree" (worktree is roadmap)

[models]
coordinator = "deepseek/deepseek-v4.1-flash"
subagent = "deepseek/deepseek-v4.1-flash"
reviewer = "deepseek/deepseek-v4.1-flash"
drafter = "deepseek/deepseek-v4.1-flash"   # planned: From Transcript proposals
api_url = "https://openrouter.ai/api/v1/chat/completions"
temperature = 0.0

[limits]
max_concurrent_tickets = 1
max_parallel_subagents = 8        # planned default becomes 8; current is 4
max_parallel_requests = 16        # planned: global model-request cap
max_changed_lines = 399
max_subagent_seconds = 900
max_turns = 40
tool_result_max_chars = 8000
bash_timeout_s = 60
default_timer_secs = 10
max_timer_secs = 120
stream_idle_timeout_s = 120       # planned: per-chunk stream idle timeout
request_timeout_s = 1800          # planned: total request safety cap (30 min)
stuck_after_s = 180               # planned: stuck-agent threshold

[bash]
allow = []               # empty = any command a granted bash tool may run
```

`ren config schema` prints the JSON Schema. Environment overrides:
`OPENROUTER_API_KEY` (required for live runs), `REN_PORT`, `REN_HOST`,
`REN_MODEL`, `REN_API_URL`.

`bash.allow` is an optional prefix allowlist. When non-empty, a subagent's
`bash` tool may only run commands whose first token (or full command) matches an
entry. The tool grant itself is the capability; remove `bash` from a subagent's
tool list to remove shell access.

`models.drafter` is used only by the From Transcript flow. It proposes 3–6
acceptance criteria, each under 10 words.

`max_parallel_subagents` is the per-ticket subagent queue limit.
`max_parallel_requests` is a global model-request limit; extra requests wait and
429/5xx responses back off with jitter.

**Planned stream timeouts:** connect timeout `30 s`, per-chunk idle
`stream_idle_timeout_s` (120), and a total request safety cap
`request_timeout_s` (1800, 30 min). Transport errors retry the whole stream with
backoff and reset live deltas.

## `.ren/COORDINATOR.md`

This is prose appended to the coordinator system prompt. It is the one place to
describe project workflows, how to split work, how to direct subagents, and
coding preferences. The coordinator can propose edits during the retro; a
write-enabled subagent applies them after human approval.

Subagent guidance is inline: the coordinator writes each subagent's task and
system prompt at spawn time, using what it learned from this file.

## `.ren/tools.toml`

Project tools are MCP stdio servers. Ren starts each server, calls `tools/list`,
and registers the advertised tools. A subagent can only use tools the
coordinator names in its spawn call.

```toml
schema_version = 1

[[servers]]
name = "ci"
command = "pixi"
args = ["run", "mcp-ci"]
env = {}
tools = ["all-checks"]   # optional allowlist; all tools if omitted
parallel = false         # serialize calls to this server by default
```

## `.ren/ren.db`

SQLite in WAL mode. The event log is the durable record: ticket lifecycle,
comments, agent messages, tool calls and results, timers, review verdicts, retro
answers, proposals, and (planned) human interactions. Token deltas are
live-only.

## `.ren/server.json` and locking

The running server writes `server.json` with its pid, host, port, and URL.
**Planned:** a workspace lock (`.ren/server.lock`) is acquired before the
database is opened. A second `ren serve` refuses with the existing URL and exits
non-zero. Recovery (stale agents, orphaned `working` tickets) only runs under the
lock, after the port is bound.
