"""The command line: interactive chat by default, one-shot for scripting,
schema dump.

The chat session keeps one bounded `MemoryStore` alive for its lifetime, so
context accumulates across turns while the main agent's transcript stays
trimmed to a few text turns.
Tool calls and tool output are never replayed; durable context lives in memory.
"""

from __future__ import annotations

import asyncio
import json
import sys
from pathlib import Path

from ren import config
from ren.agent import main_tools, run_agent
from ren.contracts import ChatMessage
from ren.limits import LimitExceeded
from ren.llm import LLMError
from ren.memory import MemoryStore
from ren.orchestrator import GateError, Orchestrator
from ren.prompts import main_system
from ren.task import json_schemas

BOLD = "\033[1m"
DIM = "\033[2m"
CYAN = "\033[36m"
RED = "\033[31m"
RESET = "\033[0m"

USAGE = f"""{BOLD}ren{RESET} - a coding agent for humans

Usage:
  ren "intent"     run one intent to completion and exit
  ren              start the interactive chat
  ren schema       print the four contract JSON Schemas
  ren --help       show this message

Chat commands: /help  /keys  /clear  /q"""

HELP = f"""{DIM}/help   show this
/keys   list memory keys (the agent's whole window)
/clear  forget the chat transcript (memory is kept)
/q      quit{RESET}"""


def render_keys(store: MemoryStore) -> str:
    """One line per memory key, or `(empty)`."""
    keys = store.keys()
    if not keys:
        return "(empty)"
    return "\n".join(
        f"{info['key']}  [{info['kind']}] {info['chars']}b {info['status']}"
        for info in keys
    )


async def run_turn(
    intent: str,
    root: Path,
    store: MemoryStore,
    history: list[ChatMessage] | None = None,
) -> str:
    """One main-agent turn. A fresh plan per intent; the store persists."""
    orchestrator = Orchestrator(store)
    return await run_agent(
        system=main_system(render_keys(store)),
        task=intent,
        tools=main_tools(orchestrator, root=root),
        label="main",
        root=root,
        stream_output=True,
        history=history,
    )


async def repl(root: Path) -> None:
    """The interactive chat loop."""
    store = MemoryStore()
    history: list[ChatMessage] = []
    print(USAGE)
    while True:
        try:
            line = await asyncio.to_thread(input, f"{BOLD}>{RESET} ")
        except (EOFError, KeyboardInterrupt):
            print()
            break
        text = line.strip()
        if not text:
            continue
        if text in ("/q", "/quit"):
            break
        if text == "/help":
            print(HELP)
            continue
        if text == "/keys":
            print(render_keys(store))
            continue
        if text == "/clear":
            history.clear()
            continue
        reply = await run_turn(text, root, store, history)
        print()
        history.append(ChatMessage(role="user", content=text))
        history.append(ChatMessage(role="assistant", content=reply))
        del history[: -config.CHAT_HISTORY_MAX]


def one_shot(intent: str, root: Path) -> None:
    """Run one intent to completion and print the plan summary."""

    async def _run() -> None:
        store = MemoryStore()
        orchestrator = Orchestrator(store)
        await run_agent(
            system=main_system(render_keys(store)),
            task=intent,
            tools=main_tools(orchestrator, root=root),
            label="main",
            root=root,
            stream_output=True,
        )
        print()
        print(json.dumps(orchestrator.summary(), indent=2))

    asyncio.run(_run())


def main() -> None:
    """Parse `sys.argv` and dispatch to help, schema, one-shot, or the chat."""
    args = sys.argv[1:]
    root = Path.cwd()
    try:
        if not args:
            asyncio.run(repl(root))
        elif args[0] in ("--help", "-h"):
            print(USAGE)
        else:
            one_shot(" ".join(args), root)
    except (GateError, LLMError, LimitExceeded, RuntimeError) as exc:
        print(f"{RED}error: {exc}{RESET}", file=sys.stderr)
        raise SystemExit(1) from exc
