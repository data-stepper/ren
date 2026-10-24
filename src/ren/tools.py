"""Tool implementations and their OpenAI tool schemas.

Every tool returns a string and accepts the dispatch's `root` and `scope`.
Filesystem tools resolve every path through the scope guard, so a role can
only reach what it was granted. Tool sets are grouped by role; capability is
membership, not prompt text.
"""

from __future__ import annotations

import asyncio
import json
import re
from collections.abc import Awaitable, Callable
from dataclasses import dataclass
from pathlib import Path
from typing import Literal, Protocol, cast

from ren import config
from ren.contracts import (
    FunctionSchema,
    JsonValue,
    ParameterSpec,
    ReportDict,
    ToolParameters,
    ToolSchema,
)
from ren.guard import Scope
from ren.memory import KINDS, MemoryRuleError, MemoryStore, MemoryView
from ren.task import validate_report

type Memory = MemoryStore | MemoryView


class ToolFunc(Protocol):
    """A tool body, called with the model's JSON arguments as keywords.

    `root` and `scope` are injected by the loop and never come from the model.
    """

    async def __call__(self, **kwargs: object) -> str: ...


def bind_tool(function: Callable[..., Awaitable[str]]) -> ToolFunc:
    """Bind a strongly typed tool function to the loop's keyword interface."""
    return cast(ToolFunc, function)


@dataclass(frozen=True)
class ToolParam:
    """One tool parameter. `required` becomes the schema's `required` list."""

    type: Literal["string", "number"]
    required: bool = True


@dataclass
class Tool:
    """A callable tool plus the metadata the model sees."""

    name: str
    description: str
    params: dict[str, ToolParam]
    func: ToolFunc


@dataclass
class ReportBox:
    """The actor's terminal report. Empty until the actor calls `report`."""

    report: ReportDict | None = None


def make_schema(tools: dict[str, Tool]) -> list[ToolSchema]:
    """Render the model-facing JSON schemas for a tool set."""
    schemas: list[ToolSchema] = []
    for tool in tools.values():
        properties: dict[str, ParameterSpec] = {
            name: {"type": param.type} for name, param in tool.params.items()
        }
        required = [
            name for name, param in tool.params.items() if param.required
        ]
        schemas.append(
            ToolSchema(
                type="function",
                function=FunctionSchema(
                    name=tool.name,
                    description=tool.description,
                    parameters=ToolParameters(
                        type="object",
                        properties=properties,
                        required=required,
                    ),
                ),
            )
        )
    return schemas


def _authorize(
    name: str, path: str, root: Path | None, scope: Scope | None
) -> Path:
    """Check the tool grant and resolve `path` inside the granted roots."""
    if scope is not None:
        scope.check_tool(name)
        return scope.resolve(path)
    if root is None:
        raise ValueError(f"{name}: root is required")
    candidate = (root / path).resolve()
    if not candidate.is_relative_to(root.resolve()):
        raise ValueError(f"{name}: {path!r} is outside the workspace")
    return candidate


# --- read-only tools -------------------------------------------------------


async def read(
    path: str,
    offset: int = 0,
    limit: int = 0,
    *,
    root: Path | None = None,
    scope: Scope | None = None,
) -> str:
    """Read a file with line numbers, capped by size and line count."""
    target = _authorize("read", path, root, scope)
    if not target.is_file():
        return f"error: {path} is not a file"
    raw = target.read_bytes()[: config.READ_MAX_BYTES]
    lines = raw.decode("utf-8", errors="replace").splitlines()
    start = max(0, offset)
    if limit > 0:
        lines = lines[start : start + limit]
    else:
        lines = lines[start : start + config.READ_MAX_LINES]
    return "\n".join(
        f"{start + index + 1:>6}\t{line}" for index, line in enumerate(lines)
    )


async def glob(
    pattern: str,
    path: str = ".",
    *,
    root: Path | None = None,
    scope: Scope | None = None,
) -> str:
    """Find files by glob pattern, newest first, capped."""
    base = _authorize("glob", path, root, scope)
    if not base.is_dir():
        return f"error: {path} is not a directory"
    matches = sorted(
        base.glob(pattern), key=lambda item: item.stat().st_mtime, reverse=True
    )[: config.GLOB_MAX]
    if not matches:
        return "(no matches)"
    return "\n".join(str(item) for item in matches)


async def grep(
    pattern: str,
    path: str = ".",
    *,
    root: Path | None = None,
    scope: Scope | None = None,
) -> str:
    """Search files by regex, capped by hits, file size, and line width."""
    base = _authorize("grep", path, root, scope)
    try:
        regex = re.compile(pattern)
    except re.error as exc:
        return f"error: invalid pattern: {exc}"
    files = [base] if base.is_file() else sorted(base.rglob("*"))
    hits: list[str] = []
    for candidate in files:
        if len(hits) >= config.GREP_MAX_HITS:
            break
        if not candidate.is_file():
            continue
        try:
            if candidate.stat().st_size > config.GREP_MAX_FILE_BYTES:
                continue
            text = candidate.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        for number, line in enumerate(text.splitlines(), 1):
            if regex.search(line):
                hits.append(
                    f"{candidate}:{number}:{line[: config.GREP_MAX_LINE_CHARS]}"
                )
                if len(hits) >= config.GREP_MAX_HITS:
                    break
    if not hits:
        return "(no matches)"
    return "\n".join(hits)


async def ls(
    path: str = ".", *, root: Path | None = None, scope: Scope | None = None
) -> str:
    """List a directory, directories first, or return a file's own path."""
    target = _authorize("ls", path, root, scope)
    if target.is_file():
        return str(target)
    if not target.is_dir():
        return f"error: {path} is not a directory"
    entries = sorted(
        target.iterdir(), key=lambda item: (not item.is_dir(), item.name)
    )
    if not entries:
        return "(empty)"
    return "\n".join(
        f"{item.name}/" if item.is_dir() else item.name for item in entries
    )


# --- write tools -----------------------------------------------------------


async def write(
    path: str,
    content: str,
    *,
    root: Path | None = None,
    scope: Scope | None = None,
) -> str:
    """Write content to a file after budget checks."""
    target = _authorize("write", path, root, scope)
    if scope is not None:
        scope.check_write(target, content)
    try:
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")
    except OSError as exc:
        return f"error: cannot write {path}: {exc}"
    if scope is not None:
        scope.record_write(target, content)
    return f"wrote {len(content)} chars to {path}"


async def edit(
    path: str,
    old: str,
    new: str,
    *,
    root: Path | None = None,
    scope: Scope | None = None,
) -> str:
    """Replace a unique old string with new text after budget checks."""
    target = _authorize("edit", path, root, scope)
    if not target.is_file():
        return f"error: {path} is not a file"
    text = target.read_text(encoding="utf-8")
    count = text.count(old)
    if count == 0:
        return f"error: old text not found in {path}"
    if count > 1:
        return f"error: old text appears {count} times in {path}"
    if scope is not None:
        scope.check_write(target, new)
    target.write_text(text.replace(old, new, 1), encoding="utf-8")
    if scope is not None:
        scope.record_write(target, new)
    return f"edited {path}"


async def bash(
    cmd: str, *, root: Path | None = None, scope: Scope | None = None
) -> str:
    """Run a shell command from the task allowlist, capped and time-limited."""
    if scope is not None:
        scope.check_tool("bash")
        scope.check_bash(cmd)
    if scope is not None and scope.roots:
        cwd = scope.roots[0]
    elif root is not None:
        cwd = root
    else:
        return "error: no workspace root"
    process = await asyncio.create_subprocess_shell(
        cmd,
        cwd=str(cwd),
        stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.STDOUT,
    )
    try:
        output, _ = await asyncio.wait_for(
            process.communicate(), timeout=config.BASH_TIMEOUT_S
        )
    except TimeoutError:
        process.kill()
        await process.wait()
        return "error: command timed out"
    text = (output or b"").decode("utf-8", errors="replace")
    return f"exit {process.returncode}\n{text[: config.BASH_MAX_CHARS]}"


# --- memory tools (bound to a store) ---------------------------------------


def memory_tools(store: Memory) -> dict[str, Tool]:
    """Memory tools every role may use: read, search, write."""

    async def memory_read(
        key: str, *, root: Path | None = None, scope: Scope | None = None
    ) -> str:
        """Read one memory value by key."""
        try:
            entry = store.read(key)
        except KeyError:
            return f"error: no memory entry {key!r}"
        return json.dumps(entry.to_dict())

    async def memory_search(
        substring: str, *, root: Path | None = None, scope: Scope | None = None
    ) -> str:
        """Search memory values, returning key and excerpt."""
        hits = store.search(substring)
        if not hits:
            return "(no matches)"
        return json.dumps(hits)

    async def memory_write(
        key: str,
        kind: str,
        value: str,
        provenance: str,
        *,
        root: Path | None = None,
        scope: Scope | None = None,
    ) -> str:
        """Write a memory entry, capped and deduplicated."""
        if kind not in KINDS:
            return f"error: unknown kind {kind!r}"
        try:
            entry = store.write(key, kind, value, provenance)
        except MemoryRuleError as exc:
            return f"error: {exc}"
        return json.dumps(entry.to_dict())

    return {
        "memory_read": Tool(
            "memory_read",
            "Read one memory value by key.",
            {"key": ToolParam("string")},
            bind_tool(memory_read),
        ),
        "memory_search": Tool(
            "memory_search",
            "Search memory values, returns key and excerpt.",
            {"substring": ToolParam("string")},
            bind_tool(memory_search),
        ),
        "memory_write": Tool(
            "memory_write",
            "Write a memory entry (key, kind, value, provenance). "
            "Capped and deduplicated.",
            {
                "key": ToolParam("string"),
                "kind": ToolParam("string"),
                "value": ToolParam("string"),
                "provenance": ToolParam("string"),
            },
            bind_tool(memory_write),
        ),
    }


def report_tool(box: ReportBox) -> Tool:
    """The actor's terminal tool. It records a report; it grants no done."""

    async def report(
        report: str, *, root: Path | None = None, scope: Scope | None = None
    ) -> str:
        """Record the actor's structured report."""
        try:
            data: JsonValue = json.loads(report)
        except json.JSONDecodeError as exc:
            return f"error: report is not JSON: {exc}"
        if not isinstance(data, dict):
            return "error: report must be a JSON object"
        parsed = cast(ReportDict, data)
        errors = validate_report(parsed)
        if errors:
            return "error: " + "; ".join(errors)
        box.report = parsed
        return "report recorded"

    return Tool(
        "report",
        "Finish the task with a structured ActorReport as a JSON string "
        '{"status":"done|blocked|failed","criteria_results":[...],"blocker":...}.',
        {"report": ToolParam("string")},
        bind_tool(report),
    )


# --- role tool sets --------------------------------------------------------


def read_only_tools() -> dict[str, Tool]:
    """The fixed read-only toolset: read, glob, grep, ls."""
    return {tool.name: tool for tool in (_READ, _GLOB, _GREP, _LS)}


def actor_tools(scope: Scope, store: Memory, box: ReportBox) -> dict[str, Tool]:
    """The actor's toolset: granted tools plus memory_read and report."""
    ceiling = {
        **read_only_tools(),
        **{tool.name: tool for tool in (_WRITE, _EDIT, _BASH)},
    }
    tools = {
        name: tool for name, tool in ceiling.items() if name in scope.allow
    }
    tools["memory_read"] = memory_tools(store)["memory_read"]
    tools["report"] = report_tool(box)
    return tools


def curator_tools(store: Memory) -> dict[str, Tool]:
    """The curator's toolset: read-only tools plus memory read and write."""
    tools = read_only_tools()
    memory = memory_tools(store)
    tools["memory_read"] = memory["memory_read"]
    tools["memory_search"] = memory["memory_search"]
    tools["memory_write"] = memory["memory_write"]
    return tools


_READ = Tool(
    "read",
    "Read a file with line numbers.",
    {
        "path": ToolParam("string"),
        "offset": ToolParam("number", False),
        "limit": ToolParam("number", False),
    },
    bind_tool(read),
)
_GLOB = Tool(
    "glob",
    "Find files by glob pattern.",
    {"pattern": ToolParam("string"), "path": ToolParam("string", False)},
    bind_tool(glob),
)
_GREP = Tool(
    "grep",
    "Search files by regex.",
    {"pattern": ToolParam("string"), "path": ToolParam("string", False)},
    bind_tool(grep),
)
_LS = Tool(
    "ls",
    "List a directory.",
    {"path": ToolParam("string", False)},
    bind_tool(ls),
)
_WRITE = Tool(
    "write",
    "Write content to a file.",
    {"path": ToolParam("string"), "content": ToolParam("string")},
    bind_tool(write),
)
_EDIT = Tool(
    "edit",
    "Replace a unique old string with new text.",
    {
        "path": ToolParam("string"),
        "old": ToolParam("string"),
        "new": ToolParam("string"),
    },
    bind_tool(edit),
)
_BASH = Tool(
    "bash",
    "Run a shell command from the task allowlist.",
    {"cmd": ToolParam("string")},
    bind_tool(bash),
)
