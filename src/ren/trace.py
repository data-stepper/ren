"""In-process trace of agent events.

A bounded, append-only list of events emitted by the loop for observability:
what was dispatched, what it cost, and what was refused. Single-threaded
asyncio, so appends are atomic between awaits and no lock is needed.
"""

from __future__ import annotations

import time
from typing import cast

from ren.contracts import TraceEvent

TRACE_MAX = 500

_events: list[TraceEvent] = []
_seq = 0


def emit(**event: object) -> None:
    """Append one event, assigning the next sequence number and a timestamp."""
    global _seq
    _seq += 1
    record = cast(TraceEvent, {"seq": _seq, "ts": time.time(), **event})
    _events.append(record)
    if len(_events) > TRACE_MAX:
        del _events[: len(_events) - TRACE_MAX]


def snapshot(since: int = 0) -> list[TraceEvent]:
    """Return the events with `seq >= since`."""
    return [event for event in _events if event.get("seq", 0) >= since]


def current_seq() -> int:
    """Return the latest sequence number, a start marker for observers."""
    return _seq


def format_events(events: list[TraceEvent]) -> str:
    """Render `events` as a compact fixed-width table."""
    header = "seq   kind     turn      step  name              status  ms"
    lines = [header]
    for event in events:
        lines.append(
            f"{event.get('seq', 0):<5} "
            f"{str(event.get('kind', '')):<8} "
            f"{str(event.get('turn', '')):<9} "
            f"{event.get('step', 0):<5} "
            f"{str(event.get('name', '')):<17} "
            f"{str(event.get('status', '')):<7} "
            f"{event.get('duration_ms', 0)}"
        )
    return "\n".join(lines)


def reset() -> None:
    """Clear all state. Tests only."""
    global _seq
    _events.clear()
    _seq = 0
