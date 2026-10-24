"""Tool-call enforcement: the rules that are mechanisms, not prompt requests.

A `Scope` is built from a certified task and passed into every tool call of a
dispatch. It decides which paths may be touched, which bash commands may run,
and how many lines and files may change. Every check refuses before the action
lands and is falsifiable by a test.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from pathlib import Path

from ren.contracts import TaskDict

READ_TOOLS = frozenset({"read", "glob", "grep", "ls"})


class ScopeError(Exception):
    """A tool call would leave the granted scope. Surfaced to the agent."""


@dataclass
class Scope:
    """The grant a single dispatch runs under."""

    roots: list[Path]
    allow: set[str]
    bash: list[str] = field(default_factory=list)
    max_lines_written: int | None = None
    max_files_touched: int | None = None
    _touched: set[str] = field(default_factory=set, repr=False)
    _lines: int = 0

    def resolve(self, path: str) -> Path:
        """Resolve `path` against the granted roots, or raise `ScopeError`."""
        if not path:
            raise ScopeError("a path argument is required")
        if not self.roots:
            raise ScopeError("no roots were granted")
        candidate = Path(path)
        if not candidate.is_absolute():
            candidate = self.roots[0] / candidate
        candidate = candidate.resolve()
        for root in self.roots:
            resolved_root = root.resolve()
            if candidate == resolved_root or candidate.is_relative_to(
                resolved_root
            ):
                return candidate
        raise ScopeError(f"path {path!r} is outside the granted roots")

    def check_tool(self, name: str) -> None:
        """Raise `ScopeError` unless `name` is in the granted tool set."""
        if name not in self.allow:
            raise ScopeError(f"tool {name!r} is not granted")

    def check_bash(self, cmd: str) -> None:
        """Raise `ScopeError` unless `cmd` matches a granted bash pattern."""
        command = cmd.strip()
        if not command:
            raise ScopeError("a command is required")
        for pattern in self.bash:
            if command == pattern or command.startswith(pattern + " "):
                return
        raise ScopeError(f"command is not allowed: {command!r}")

    def check_write(self, target: Path, new_text: str) -> None:
        """Refuse a write that would exceed a line or file budget."""
        lines = self._lines + len(new_text.splitlines())
        files = len(self._touched | {str(target)})
        if (
            self.max_lines_written is not None
            and lines > self.max_lines_written
        ):
            raise ScopeError(
                f"line budget would be exceeded: {lines} > "
                f"{self.max_lines_written}"
            )
        if (
            self.max_files_touched is not None
            and files > self.max_files_touched
        ):
            raise ScopeError(
                f"file budget would be exceeded: {files} > "
                f"{self.max_files_touched}"
            )

    def record_write(self, target: Path, new_text: str) -> None:
        """Account for a landed write against the line and file budgets."""
        self._touched.add(str(target))
        self._lines += len(new_text.splitlines())


def _resolve_roots(raw: list[str], workspace: Path) -> list[Path]:
    """Resolve granted roots against the workspace, absolute or relative."""
    if not raw:
        return [workspace.resolve()]
    roots: list[Path] = []
    for item in raw:
        candidate = Path(item)
        if not candidate.is_absolute():
            candidate = workspace / candidate
        roots.append(candidate.resolve())
    return roots


def make_scope(task: TaskDict, workspace: Path) -> Scope:
    """Build the grant for one actor dispatch from a certified task."""
    tools = task.get("tools") or {}
    limits = task.get("limits") or {}
    return Scope(
        roots=_resolve_roots(list(tools.get("roots") or []), workspace),
        allow=set(tools.get("allow") or []),
        bash=list(tools.get("bash") or []),
        max_lines_written=limits.get("max_lines_written"),
        max_files_touched=limits.get("max_files_touched"),
    )


def read_scope(workspace: Path) -> Scope:
    """The fixed read-only grant for a curator dispatch."""
    return Scope(roots=[workspace.resolve()], allow=set(READ_TOOLS))
