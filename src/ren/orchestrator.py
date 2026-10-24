"""Phase gates, the plan DAG, and retry accounting.

The main agent decides what to dispatch. This module decides whether a
dispatch is legal: a task must be certified before an actor runs, its
dependencies must be verified, two active actors may not share a writable root,
and a criterion may not be retried forever. These are checks in code, not
requests in a prompt.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from pathlib import Path

from ren import config
from ren.contracts import PlanSummary, TaskDict
from ren.memory import MemoryStore
from ren.task import validate_task


class GateError(Exception):
    """An illegal dispatch. Surfaced to the main agent, which must choose."""


@dataclass
class Plan:
    """The task DAG, its phase, and retry accounting."""

    tasks: dict[str, TaskDict] = field(default_factory=dict)
    order: list[str] = field(default_factory=list)
    verified: set[str] = field(default_factory=set)
    work_tasks: set[str] = field(default_factory=set)
    materialize_tasks: set[str] = field(default_factory=set)
    attempts: dict[str, int] = field(default_factory=dict)
    active_roots: list[list[Path]] = field(default_factory=list)

    def status(self, task_id: str) -> str:
        """`verified` or `todo`."""
        return "verified" if task_id in self.verified else "todo"


class Orchestrator:
    """Owns the plan and every phase gate. One instance per run."""

    def __init__(self, store: MemoryStore) -> None:
        self.store = store
        self.plan = Plan()
        self.phase = "curate"

    def register_task(self, task: TaskDict) -> None:
        """Validate and register a work task, entering the act phase."""
        errors = validate_task(task)
        if errors:
            raise GateError("task is not ready: " + "; ".join(errors))
        task_id = str(task.get("id"))
        self.plan.tasks[task_id] = task
        if task_id not in self.plan.order:
            self.plan.order.append(task_id)
        self.plan.work_tasks.add(task_id)
        self.phase = "act"
        self.store.write(
            f"task.{task_id}.definition",
            "task",
            _short(task),
            {"source": "orchestrator"},
        )

    def register_materialize_task(self, task: TaskDict) -> None:
        """Validate and register a materialize task, requiring all work done."""
        self.can_materialize()
        errors = validate_task(task)
        if errors:
            raise GateError("task is not ready: " + "; ".join(errors))
        task_id = str(task.get("id"))
        self.plan.tasks[task_id] = task
        if task_id not in self.plan.order:
            self.plan.order.append(task_id)
        self.plan.materialize_tasks.add(task_id)
        self.phase = "materialize"

    def certified(self, task_id: str) -> bool:
        """Whether the task has been registered."""
        return task_id in self.plan.tasks

    def task(self, task_id: str) -> TaskDict:
        """The registered task, or raise `GateError`."""
        task = self.plan.tasks.get(task_id)
        if task is None:
            raise GateError(f"unknown task {task_id!r}")
        return task

    def can_dispatch_actor(self, task_id: str) -> None:
        """Raise `GateError` unless dispatching this actor is legal."""
        if self.phase != "act":
            raise GateError(f"cannot dispatch an actor in phase {self.phase!r}")
        task = self.task(task_id)
        if task_id not in self.plan.work_tasks:
            raise GateError(f"task {task_id!r} is not a work task")
        for dependency in task.get("depends_on") or []:
            if dependency not in self.plan.verified:
                raise GateError(f"dependency {dependency!r} is not verified")
        if len(self.plan.active_roots) >= config.CONCURRENCY_CEILING:
            raise GateError("concurrency ceiling reached")
        roots = self._roots(task)
        for active in self.plan.active_roots:
            if _overlap(roots, active):
                raise GateError(
                    f"task {task_id!r} roots overlap an active actor's roots"
                )

    def enter_actor(self, task_id: str) -> None:
        """Record that an actor now holds the task's writable roots."""
        self.plan.active_roots.append(self._roots(self.task(task_id)))

    def exit_actor(self, task_id: str) -> None:
        """Release the task's writable roots."""
        roots = self._roots(self.task(task_id))
        self.plan.active_roots = [
            active for active in self.plan.active_roots if active != roots
        ]

    def record_attempt(self, task_id: str, criterion_id: str) -> None:
        """Count a failed criterion; raise `GateError` past the ceiling."""
        key = f"{task_id}:{criterion_id}"
        attempts = self.plan.attempts.get(key, 0) + 1
        self.plan.attempts[key] = attempts
        if attempts > config.VERIFY_MAX_ATTEMPTS:
            raise GateError(
                f"criterion {criterion_id!r} failed {attempts} times; escalate"
            )

    def mark_verified(self, task_id: str) -> None:
        """Mark a task verified, entering materialize when all work is done."""
        self.task(task_id)
        self.plan.verified.add(task_id)
        if self.plan.work_tasks and self.plan.work_tasks <= self.plan.verified:
            self.phase = "materialize"

    def can_materialize(self) -> None:
        """Raise `GateError` unless every work task is verified."""
        if not self.plan.work_tasks:
            raise GateError("no work task has been registered")
        unverified = self.plan.work_tasks - self.plan.verified
        if unverified:
            raise GateError(
                "unverified work tasks: " + ", ".join(sorted(unverified))
            )

    def summary(self) -> PlanSummary:
        """The run's phase, per-task status, and verified ids."""
        return PlanSummary(
            phase=self.phase,
            tasks={
                task_id: self.plan.status(task_id)
                for task_id in self.plan.order
            },
            verified=sorted(self.plan.verified),
        )

    def _roots(self, task: TaskDict) -> list[Path]:
        """The task's writable roots."""
        tools = task.get("tools") or {}
        return [Path(root) for root in tools.get("roots") or []]


def _overlap(a: list[Path], b: list[Path]) -> bool:
    """Whether two root sets overlap, at any depth."""
    for first in a:
        for second in b:
            if (
                first == second
                or first.is_relative_to(second)
                or second.is_relative_to(first)
            ):
                return True
    return False


def _short(task: TaskDict) -> str:
    """A one-line task label for the memory store."""
    criteria = task.get("criteria") or []
    return (
        f"{task.get('id', '?')}: {task.get('title', 'untitled')} "
        f"({len(criteria)} criteria)"
    )
