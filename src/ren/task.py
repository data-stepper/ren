"""The task model and its validators: Definition of Ready, Done, and schemas.

A `Task` is the only thing an actor ever receives: an intent, decidable
criteria, an explicit toolset, budgets, and an out-of-scope list. This module
owns the five-type criterion grammar, the readiness and done checks, and the
contract JSON Schemas. Nothing here calls a model.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import cast

from ren.contracts import (
    ContractSchemas,
    CriterionDict,
    CriterionType,
    EntryDict,
    JsonValue,
    LimitsDict,
    ReportDict,
    TaskDict,
    ToolsGrant,
)

CRITERION_TYPES: tuple[CriterionType, ...] = (
    "command",
    "artifact",
    "statement",
    "absence",
    "budget",
)

# Below these bounds a task may skip the loop and be proposed as a diff.
TRIVIAL_MAX_FILES = 1
TRIVIAL_MAX_LINES = 20


def _as_int(value: JsonValue, default: int) -> int:
    """`value` when it is a real int, else `default`."""
    return (
        value
        if isinstance(value, int) and not isinstance(value, bool)
        else default
    )


def _as_bool(value: JsonValue, default: bool) -> bool:
    """`value` when it is a bool, else `default`."""
    return value if isinstance(value, bool) else default


@dataclass
class Criterion:
    """One decidable condition. Type-specific fields are optional."""

    id: str
    type: CriterionType
    # command
    cmd: str = ""
    cwd: str = "."
    exit: int = 0
    # artifact
    path: str = ""
    exists: bool | None = None
    max_lines: int | None = None
    # statement and absence
    text: str = ""
    evidence_rule: str = ""
    # budget
    metric: str = ""
    bound: int | None = None


@dataclass
class Task:
    """A Definition-of-Ready-certified unit of work."""

    id: str
    title: str
    intent: str
    criteria: list[Criterion] = field(default_factory=list)
    out_of_scope: list[str] = field(default_factory=list)
    tools: ToolsGrant = field(
        default_factory=lambda: ToolsGrant(allow=[], bash=[], roots=[])
    )
    limits: LimitsDict = field(default_factory=LimitsDict)
    inputs: list[str] = field(default_factory=list)
    outputs: list[str] = field(default_factory=list)
    depends_on: list[str] = field(default_factory=list)

    @classmethod
    def from_dict(cls, data: TaskDict) -> Task:
        """Parse an untrusted task record into a `Task`."""
        criteria = []
        for raw in data.get("criteria", []):
            expect = raw.get("expect") or {}
            exists = expect.get("exists")
            max_lines = expect.get("max_lines")
            criteria.append(
                Criterion(
                    id=str(raw.get("id", "")),
                    type=cast(CriterionType, str(raw.get("type", ""))),
                    cmd=str(raw.get("cmd", "")),
                    cwd=str(raw.get("cwd", ".")),
                    exit=_as_int(expect.get("exit", 0), 0),
                    path=str(raw.get("path", "")),
                    exists=None if exists is None else _as_bool(exists, False),
                    max_lines=None
                    if max_lines is None
                    else _as_int(max_lines, 0),
                    text=str(raw.get("text", "")),
                    evidence_rule=str(raw.get("evidence_rule", "")),
                    metric=str(raw.get("metric", "")),
                    bound=raw.get("bound"),
                )
            )
        tools = data.get("tools") or ToolsGrant()
        return cls(
            id=str(data.get("id", "")),
            title=str(data.get("title", "")),
            intent=str(data.get("intent", "")),
            criteria=criteria,
            out_of_scope=list(data.get("out_of_scope") or []),
            tools=ToolsGrant(
                allow=list(tools.get("allow") or []),
                bash=list(tools.get("bash") or []),
                roots=list(tools.get("roots") or []),
            ),
            limits=data.get("limits") or LimitsDict(),
            inputs=list(data.get("inputs") or []),
            outputs=list(data.get("outputs") or []),
            depends_on=list(data.get("depends_on") or []),
        )

    def to_dict(self) -> TaskDict:
        """Render the task as a JSON-ready record."""
        criteria: list[CriterionDict] = []
        for c in self.criteria:
            item: CriterionDict = {"id": c.id, "type": c.type}
            if c.type == "command":
                item.update(cmd=c.cmd, cwd=c.cwd, expect={"exit": c.exit})
            elif c.type == "artifact":
                expect: dict[str, JsonValue] = {}
                if c.exists is not None:
                    expect["exists"] = c.exists
                if c.max_lines is not None:
                    expect["max_lines"] = c.max_lines
                item.update(path=c.path, expect=expect)
            elif c.type in ("statement", "absence"):
                item.update(text=c.text)
                if c.evidence_rule:
                    item["evidence_rule"] = c.evidence_rule
            elif c.type == "budget":
                item["metric"] = c.metric
                if c.bound is not None:
                    item["bound"] = c.bound
            criteria.append(item)
        return TaskDict(
            id=self.id,
            title=self.title,
            intent=self.intent,
            criteria=criteria,
            out_of_scope=self.out_of_scope,
            tools=self.tools,
            limits=self.limits,
            inputs=self.inputs,
            outputs=self.outputs,
            depends_on=self.depends_on,
        )


def is_trivial(task: TaskDict | Task) -> bool:
    """True when the task is small enough to propose a diff instead of running.

    A task that names no limits is not trivial: the loop decides by measure,
    never by an assumed default budget.
    """
    data = task.to_dict() if isinstance(task, Task) else task
    limits = data.get("limits")
    if not limits:
        return False
    files = limits.get("max_files_touched")
    lines = limits.get("max_lines_written")
    if files is None or lines is None:
        return False
    return files <= TRIVIAL_MAX_FILES and lines <= TRIVIAL_MAX_LINES


def _criterion_errors(c: CriterionDict, index: int) -> list[str]:
    """Definition-of-Ready violations for one criterion."""
    where = f"criteria[{index}]"
    errors: list[str] = []
    ctype = c.get("type")
    if ctype not in CRITERION_TYPES:
        return [f"{where}: unknown criterion type {ctype!r}"]
    if ctype == "command":
        if not c.get("cmd"):
            errors.append(f"{where}: command criterion needs a cmd")
    elif ctype == "artifact":
        if not c.get("path"):
            errors.append(f"{where}: artifact criterion needs a path")
        if not c.get("expect"):
            errors.append(
                f"{where}: artifact criterion needs an expect predicate"
            )
    elif ctype == "statement":
        if not c.get("text"):
            errors.append(f"{where}: statement criterion needs text")
        if not c.get("evidence_rule"):
            errors.append(
                f"{where}: statement criterion needs an evidence_rule"
            )
    elif ctype == "absence":
        if not c.get("text"):
            errors.append(f"{where}: absence criterion needs text")
    elif ctype == "budget":
        if not c.get("metric") or c.get("bound") is None:
            errors.append(f"{where}: budget criterion needs metric and bound")
    return errors


def validate_task(data: TaskDict) -> list[str]:
    """Return a list of Definition-of-Ready violations. Empty means ready."""
    errors: list[str] = []
    if not data.get("id"):
        errors.append("task: missing id")
    if not data.get("title"):
        errors.append("task: missing title")
    if not data.get("intent"):
        errors.append("task: missing intent")
    criteria = data.get("criteria")
    if not criteria:
        errors.append("task: needs at least one criterion")
    else:
        seen: set[str] = set()
        for index, criterion in enumerate(criteria):
            errors.extend(_criterion_errors(criterion, index))
            cid = criterion.get("id")
            if not cid:
                errors.append(f"criteria[{index}]: missing id")
            elif cid in seen:
                errors.append(f"criteria[{index}]: duplicate id {cid}")
            else:
                seen.add(cid)
    tools = data.get("tools") or ToolsGrant()
    if not tools.get("roots"):
        errors.append("task: tools.roots cannot be empty")
    if not tools.get("allow"):
        errors.append("task: tools.allow cannot be empty")
    if not is_trivial(data) and not data.get("out_of_scope"):
        errors.append(
            "task: out_of_scope is required above the triviality threshold"
        )
    return errors


def validate_entry(data: EntryDict) -> list[str]:
    """Rule violations for a memory entry. Empty means valid."""
    errors: list[str] = []
    for field_name in ("key", "kind", "value", "provenance"):
        if not data.get(field_name):
            errors.append(f"entry: missing {field_name}")
    if data.get("status") not in (None, "proposed", "verified", "superseded"):
        errors.append(f"entry: unknown status {data.get('status')!r}")
    return errors


def validate_report(data: ReportDict) -> list[str]:
    """Validate an actor or curator report. A `pass` must carry evidence."""
    errors: list[str] = []
    status = data.get("status")
    if status not in ("done", "blocked", "failed", "ok"):
        errors.append(f"report: unknown status {status!r}")
    for index, result in enumerate(data.get("criteria_results") or []):
        verdict = result.get("verdict")
        if verdict not in ("pass", "fail", "unknown"):
            errors.append(
                f"criteria_results[{index}]: unknown verdict {verdict!r}"
            )
        elif verdict == "pass" and not result.get("evidence"):
            errors.append(
                f"criteria_results[{index}]: a pass verdict needs evidence"
            )
    return errors


def check_dod(task: TaskDict, report: ReportDict) -> list[str]:
    """Done: every criterion passed, and every pass carried evidence."""
    errors = validate_report(report)
    passed = {
        r.get("id")
        for r in (report.get("criteria_results") or [])
        if r.get("verdict") == "pass"
    }
    for criterion in task.get("criteria", []):
        if criterion.get("id") not in passed:
            errors.append(
                f"criterion {criterion.get('id')!r} has no passing evidence"
            )
    return errors


def json_schemas() -> ContractSchemas:
    """The four frozen schemas: Entry, Task, CuratorReport, ActorReport."""
    entry: dict[str, JsonValue] = {
        "title": "Entry",
        "type": "object",
        "required": ["key", "kind", "value", "provenance", "status"],
        "properties": {
            "key": {"type": "string"},
            "kind": {"type": "string"},
            "value": {"type": "string"},
            "provenance": {"type": "object"},
            "status": {"enum": ["proposed", "verified", "superseded"]},
            "supersedes": {"type": "string"},
        },
    }
    criterion_properties: dict[str, JsonValue] = {
        "id": {"type": "string"},
        "type": {"enum": list(CRITERION_TYPES)},
        "cmd": {"type": "string"},
        "cwd": {"type": "string"},
        "expect": {"type": "object"},
        "path": {"type": "string"},
        "text": {"type": "string"},
        "evidence_rule": {"type": "string"},
        "metric": {"type": "string"},
        "bound": {"type": "integer"},
    }
    criterion: dict[str, JsonValue] = {
        "type": "object",
        "required": ["id", "type"],
        "properties": criterion_properties,
        "allOf": [
            {
                "if": {"properties": {"type": {"const": "command"}}},
                "then": {"required": ["cmd"]},
            },
            {
                "if": {"properties": {"type": {"const": "artifact"}}},
                "then": {"required": ["path", "expect"]},
            },
            {
                "if": {"properties": {"type": {"const": "statement"}}},
                "then": {"required": ["text", "evidence_rule"]},
            },
            {
                "if": {"properties": {"type": {"const": "absence"}}},
                "then": {"required": ["text"]},
            },
            {
                "if": {"properties": {"type": {"const": "budget"}}},
                "then": {"required": ["metric", "bound"]},
            },
        ],
    }
    task: dict[str, JsonValue] = {
        "title": "Task",
        "type": "object",
        "required": ["id", "title", "intent", "criteria", "tools", "limits"],
        "properties": {
            "id": {"type": "string"},
            "title": {"type": "string"},
            "intent": {"type": "string"},
            "criteria": {"type": "array", "items": criterion},
            "out_of_scope": {"type": "array", "items": {"type": "string"}},
            "tools": {
                "type": "object",
                "required": ["allow", "bash", "roots"],
                "properties": {
                    "allow": {"type": "array", "items": {"type": "string"}},
                    "bash": {"type": "array", "items": {"type": "string"}},
                    "roots": {"type": "array", "items": {"type": "string"}},
                },
            },
            "limits": {"type": "object"},
            "inputs": {"type": "array", "items": {"type": "string"}},
            "outputs": {"type": "array", "items": {"type": "string"}},
            "depends_on": {"type": "array", "items": {"type": "string"}},
        },
    }
    report: dict[str, JsonValue] = {
        "title": "Report",
        "type": "object",
        "required": ["status", "criteria_results"],
        "properties": {
            "status": {"enum": ["done", "blocked", "failed", "ok"]},
            "criteria_results": {"type": "array", "items": {"type": "object"}},
        },
    }
    return ContractSchemas(
        Entry=entry, Task=task, CuratorReport=report, ActorReport=report
    )
