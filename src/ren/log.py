"""Append-only JSONL diagnostic log, the single logging helper.

One JSON object per line, one line per event. Logging is diagnostic and must
never break a run, so a failure to write is swallowed.
"""

from __future__ import annotations

import json
import time
from pathlib import Path

from ren import config


def record(base: Path, event: str, **fields: object) -> None:
    """Append one JSONL record. `event` is "turn", "llm", or "tool".

    `base` is the workspace the log path is derived from; it is not itself a
    record field.
    """
    if not config.log_enabled():
        return
    line = json.dumps(
        {"ts": time.time(), "event": event, **fields}, default=str
    )
    try:
        path = config.log_file(base)
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open("a", encoding="utf-8") as handle:
            handle.write(line + "\n")
    except OSError:
        return
