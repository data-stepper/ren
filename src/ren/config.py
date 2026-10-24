"""Configuration and paths, with no third-party dependencies.

The only module allowed to read the environment. Everything else is a constant
or a pure function of an explicit workspace root.
"""

from __future__ import annotations

import os
from pathlib import Path

API_URL = "https://openrouter.ai/api/v1/chat/completions"
DEFAULT_MODEL = "deepseek/deepseek-v4.1-flash"

# ren's scratch directory for diagnostic logs only. Never durable knowledge,
# never committed.
WORK_DIR_NAME = ".ren"

# memory store caps
MEMORY_MAX_VALUE_CHARS = 5000
MEMORY_MAX_ENTRIES = 200
MEMORY_MAX_TASK_ENTRIES = 40

# per-dispatch limits
MAX_TURNS = 40
TIMEOUT_S = 900
MAX_COST_USD = 0.50
CONCURRENCY_CEILING = 3
VERIFY_MAX_ATTEMPTS = 2

# interactive chat: how many prior user/assistant text turns to replay to the
# main agent. Tool calls and tool output are never replayed; memory is the
# durable context.
CHAT_HISTORY_MAX = 12

# tool output caps
BASH_TIMEOUT_S = 60
BASH_MAX_CHARS = 8000
READ_MAX_BYTES = 8000
READ_MAX_LINES = 400
GLOB_MAX = 100
GREP_MAX_HITS = 100
GREP_MAX_FILE_BYTES = 1_000_000
GREP_MAX_LINE_CHARS = 200
TOOL_RESULT_MAX_CHARS = 8000
LLM_ERROR_MAX_CHARS = 500

# markers
MAX_STEPS_MARKER = "(stopped: max steps reached)"


def work_dir(root: Path) -> Path:
    """The per-workspace scratch directory. Diagnostics only."""
    return root / WORK_DIR_NAME


def model() -> str:
    """The model id, overridable with `MODEL`."""
    return os.environ.get("MODEL", DEFAULT_MODEL)


def api_key() -> str:
    """The OpenRouter key, or a raised error naming the missing variable."""
    key = os.environ.get("OPENROUTER_API_KEY")
    if not key:
        raise RuntimeError("OPENROUTER_API_KEY is not set")
    return key


def log_file(root: Path) -> Path:
    """The JSONL log path, overridable with `LOG_FILE`."""
    override = os.environ.get("LOG_FILE")
    if override:
        return Path(override)
    return work_dir(root) / "logs" / "conversation.jsonl"


def log_enabled() -> bool:
    """Whether diagnostic logging is on. `LOG=0` disables it."""
    return os.environ.get("LOG", "1") != "0"
