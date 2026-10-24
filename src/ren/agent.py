"""The one generic agent loop, reused by every role.

`run_agent` is the only loop. `dispatch_curator` and `dispatch_actor` wire it
up for the two roles and validate the structured result before anything enters
memory. The main agent's tools live here too, so its surface is exactly the
frozen six.
"""

from __future__ import annotations

import asyncio
import json
import time
from collections.abc import Callable
from pathlib import Path
from typing import cast

from ren import config, log, trace
from ren import limits as limits_mod
from ren.contracts import (
    AskFn,
    ChatFn,
    ChatMessage,
    EntryKind,
    JsonValue,
    ReportDict,
    TaskDict,
    TextCallback,
)
from ren.guard import Scope, make_scope, read_scope
from ren.llm import stream_chat
from ren.memory import KINDS, MemoryRuleError, MemoryStore
from ren.orchestrator import Orchestrator
from ren.prompts import actor_system, curator_system, materializer_system
from ren.task import validate_report
from ren.tools import (
    ReportBox,
    Tool,
    ToolParam,
    actor_tools,
    bind_tool,
    curator_tools,
    make_schema,
    memory_tools,
)


def _preview(value: object, width: int = 60) -> str:
    """One line, capped, for human-readable progress output."""
    text = " ".join(str(value).split())
    if len(text) <= width:
        return text
    return text[: width - 3] + "..."


def _cap(text: str, limit: int | None = None) -> str:
    """Cap text to a budget, keeping the head and tail and marking the cut."""
    budget = limit or config.TOOL_RESULT_MAX_CHARS
    if len(text) <= budget:
        return text
    half = budget // 2
    return (
        text[:half]
        + f"\n... ({len(text) - budget} chars cut) ...\n"
        + text[-(budget - half) :]
    )


async def _run_tool(
    tool: Tool,
    args: dict[str, JsonValue],
    label: str,
    root: Path,
    scope: Scope | None,
    *,
    turn: str,
    step: int,
) -> str:
    """Run one tool call: print progress, enforce scope, trace, and report."""
    print(f"[{label}] {tool.name} {_preview(args)}")
    start = time.monotonic()
    try:
        result = await tool.func(**args, root=root, scope=scope)
    except Exception as exc:  # noqa: BLE001 - the loop is the boundary
        result = f"error: {exc}"
    duration_ms = int((time.monotonic() - start) * 1000)
    failed = result.startswith("error:")
    trace.emit(
        kind="tool",
        label=label,
        turn=turn,
        step=step,
        name=tool.name,
        status="error" if failed else "ok",
        duration_ms=duration_ms,
        args_preview=_preview(args),
        result_preview=_preview(result),
    )
    log.record(
        root,
        "tool",
        label=label,
        turn=turn,
        step=step,
        name=tool.name,
        failed=failed,
        duration_ms=duration_ms,
        args=_preview(args),
        result=_cap(result),
    )
    print(f"  {_preview(result)}")
    return _cap(result)


async def run_agent(
    *,
    system: str,
    task: str,
    tools: dict[str, Tool],
    label: str,
    chat: ChatFn = stream_chat,
    max_steps: int | None = None,
    stream_output: bool = False,
    root: Path | None = None,
    scope: Scope | None = None,
    limits: limits_mod.Limits | None = None,
    stop_when: Callable[[], bool] | None = None,
    history: list[ChatMessage] | None = None,
) -> str:
    """The one loop: check budgets, call the model, run tools, stop."""
    budgets = limits or limits_mod.Limits()
    usage = limits_mod.Usage()
    started = time.monotonic()
    workspace = root or Path.cwd()
    turn = label
    schemas = make_schema(tools)
    messages: list[ChatMessage] = list(history or [])
    messages.insert(0, ChatMessage(role="system", content=system))
    messages.append(ChatMessage(role="user", content=task))

    def _stream(text: str) -> None:
        print(text, end="", flush=True)

    on_text: TextCallback | None = _stream if stream_output else None
    step = 0
    while True:
        if max_steps is not None and step >= max_steps:
            return config.MAX_STEPS_MARKER
        limits_mod.check(budgets, usage, time.monotonic() - started)
        try:
            reply = await asyncio.wait_for(
                chat(messages, schemas, on_text=on_text),
                timeout=budgets.timeout_s,
            )
        except TimeoutError:
            return "error: model call timed out"
        usage.add(reply)
        messages.append(reply)
        step += 1
        log.record(
            workspace,
            "turn",
            label=label,
            turn=turn,
            step=step,
            turns=usage.turns,
            cost_usd=usage.cost_usd,
        )
        trace.emit(
            kind="turn",
            label=label,
            turn=turn,
            step=step,
            n_messages=len(messages),
        )
        calls = reply.get("tool_calls") or []
        if not calls:
            return reply.get("content", "")
        for call in calls:
            payload = cast(dict[str, JsonValue], call)
            result = await _execute(
                tools, payload, label, workspace, scope, turn=turn, step=step
            )
            messages.append(
                ChatMessage(
                    role="tool",
                    content=result,
                    tool_call_id=str(call.get("id", "")),
                )
            )
        if stop_when is not None and stop_when():
            return reply.get("content", "")


async def _execute(
    tools: dict[str, Tool],
    call: dict[str, JsonValue],
    label: str,
    root: Path,
    scope: Scope | None,
    *,
    turn: str,
    step: int,
) -> str:
    """Dispatch one tool call by name, parsing its JSON arguments."""
    function = call.get("function")
    if not isinstance(function, dict):
        return "error: tool call is missing a function"
    name = function.get("name")
    if not isinstance(name, str) or not name:
        return "error: tool call is missing a name"
    tool = tools.get(name)
    if tool is None:
        return f"error: unknown tool {name!r}"
    args: dict[str, JsonValue] = {}
    raw = function.get("arguments")
    if isinstance(raw, str) and raw.strip():
        try:
            parsed = json.loads(raw)
        except json.JSONDecodeError as exc:
            return f"error: arguments are not JSON: {exc}"
        if not isinstance(parsed, dict):
            return "error: arguments must be a JSON object"
        args = cast(dict[str, JsonValue], parsed)
    return await _run_tool(tool, args, label, root, scope, turn=turn, step=step)


def _parse_json(text: str) -> dict[str, JsonValue] | None:
    """Extract the first JSON object from a model reply, or None."""
    start = text.find("{")
    end = text.rfind("}")
    if start < 0 or end <= start:
        return None
    try:
        parsed = json.loads(text[start : end + 1])
    except json.JSONDecodeError:
        return None
    if not isinstance(parsed, dict):
        return None
    return cast(dict[str, JsonValue], parsed)


# --- dispatch: the two subagent roles --------------------------------------


def _record_entry(store: MemoryStore, raw: JsonValue) -> None:
    """Store one curator-produced entry, ignoring malformed ones."""
    if not isinstance(raw, dict):
        return
    key = raw.get("key")
    kind = raw.get("kind")
    value = raw.get("value")
    provenance = raw.get("provenance")
    if not all(
        isinstance(item, str) for item in (key, kind, value, provenance)
    ):
        return
    if kind not in KINDS:
        return
    try:
        store.write(
            cast(str, key),
            cast(EntryKind, kind),
            cast(str, value),
            cast(str, provenance),
        )
    except MemoryRuleError:
        return


async def dispatch_curator(
    kind: str,
    question: str,
    inputs: str = "",
    *,
    orchestrator: Orchestrator,
    root: Path | None = None,
    chat: ChatFn = stream_chat,
    scope: Scope | None = None,
) -> str:
    """Run one read-only curator task. Validate and record its result."""
    workspace = root or Path.cwd()
    read_only = scope or read_scope(workspace)
    prefixes = [item.strip() for item in inputs.split(",") if item.strip()]
    view = orchestrator.store.subset(prefixes)
    reply = await run_agent(
        system=curator_system(kind),
        task=question,
        tools=curator_tools(view),
        label=f"curator:{kind}",
        chat=chat,
        root=workspace,
        scope=read_only,
    )
    data = _parse_json(reply)
    if data is None:
        return "error: curator did not return a JSON object"
    entries = data.get("entries")
    if isinstance(entries, list):
        for raw in entries:
            _record_entry(orchestrator.store, raw)
    task = data.get("task")
    if kind == "draft_task" and isinstance(task, dict):
        orchestrator.register_task(cast(TaskDict, task))
    report = data.get("report")
    if kind == "verify" and isinstance(report, dict):
        parsed = cast(ReportDict, report)
        task_id = str(parsed.get("task_id", ""))
        if (
            not validate_report(parsed)
            and task_id
            and orchestrator.certified(task_id)
        ):
            orchestrator.mark_verified(task_id)
    return json.dumps(data)


async def dispatch_actor(
    task_id: str,
    *,
    orchestrator: Orchestrator,
    root: Path | None = None,
    chat: ChatFn = stream_chat,
) -> str:
    """Run one actor against a certified task. Return a validated report."""
    workspace = root or Path.cwd()
    orchestrator.can_dispatch_actor(task_id)
    task = orchestrator.task(task_id)
    scope = make_scope(task, workspace)
    box = ReportBox()
    materializing = task_id in orchestrator.plan.materialize_tasks
    system = (
        materializer_system()
        if materializing
        else actor_system(json.dumps(task))
    )
    orchestrator.enter_actor(task_id)
    try:
        reply = await run_agent(
            system=system,
            task=str(task.get("intent", "")),
            tools=actor_tools(scope, orchestrator.store, box),
            label=f"actor:{task_id}",
            chat=chat,
            root=workspace,
            scope=scope,
            limits=limits_mod.Limits.from_task(task),
            stop_when=lambda: box.report is not None,
        )
    finally:
        orchestrator.exit_actor(task_id)
    if box.report is None:
        return json.dumps(
            ReportDict(status="failed", error=f"actor did not report: {reply}")
        )
    return json.dumps(box.report)


# --- the main agent's frozen six tools -------------------------------------


async def _ask_human(question: str, options: list[str]) -> str:
    """Prompt on stdout and read one line from stdin."""
    print(question)
    for index, option in enumerate(options, 1):
        print(f"  {index}. {option}")
    try:
        answer = await asyncio.to_thread(input, "> ")
    except EOFError:
        return options[0] if options else ""
    return answer.strip()


def main_tools(
    orchestrator: Orchestrator,
    *,
    root: Path | None = None,
    chat: ChatFn = stream_chat,
    ask: AskFn = _ask_human,
) -> dict[str, Tool]:
    """The frozen six: memory read/search/write, two dispatches, ask_human."""
    tools = memory_tools(orchestrator.store)

    async def dispatch_curator_tool(
        kind: str,
        question: str,
        inputs: str = "",
        *,
        root: Path | None = None,
        scope: Scope | None = None,
    ) -> str:
        return await dispatch_curator(
            kind,
            question,
            inputs,
            orchestrator=orchestrator,
            root=root,
            chat=chat,
        )

    async def dispatch_actor_tool(
        task_id: str,
        *,
        root: Path | None = None,
        scope: Scope | None = None,
    ) -> str:
        return await dispatch_actor(
            task_id, orchestrator=orchestrator, root=root, chat=chat
        )

    async def ask_human(
        question: str,
        options: str = "",
        *,
        root: Path | None = None,
        scope: Scope | None = None,
    ) -> str:
        parsed = [item.strip() for item in options.split(",") if item.strip()]
        return await ask(question, parsed)

    tools["dispatch_curator"] = Tool(
        "dispatch_curator",
        "Run a read-only curator task: survey | draft_task | verify | "
        "draft_materialization.",
        {
            "kind": ToolParam("string"),
            "question": ToolParam("string"),
            "inputs": ToolParam("string", False),
        },
        bind_tool(dispatch_curator_tool),
    )
    tools["dispatch_actor"] = Tool(
        "dispatch_actor",
        "Run the actor for one certified task id.",
        {"task_id": ToolParam("string")},
        bind_tool(dispatch_actor_tool),
    )
    tools["ask_human"] = Tool(
        "ask_human",
        "Ask the human a judgement question with comma-separated options.",
        {
            "question": ToolParam("string"),
            "options": ToolParam("string", False),
        },
        bind_tool(ask_human),
    )
    return tools
