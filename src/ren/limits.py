"""Per-dispatch budgets (turns, seconds, cost), enforced mid-stream.

A dispatch that breaches a budget is stopped; it does not get to finish and
report success. Cost comes from the provider's usage block when present and
stays 0.0 otherwise, so the mechanism is present without faking numbers.
"""

from __future__ import annotations

from dataclasses import dataclass

from ren import config
from ren.contracts import ChatMessage, TaskDict


class LimitExceeded(Exception):
    """A dispatch ran past a hard budget."""


def _number(value: object, default: float) -> float:
    """`value` when it is a real number, else `default`."""
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        return default
    return float(value)


@dataclass
class Limits:
    max_turns: int = config.MAX_TURNS
    timeout_s: float = config.TIMEOUT_S
    max_cost_usd: float = config.MAX_COST_USD

    @classmethod
    def from_task(cls, task: TaskDict | None) -> Limits:
        """Build budgets from a task's `limits`, else the defaults."""
        limits = (task or {}).get("limits") or {}
        return cls(
            max_turns=int(_number(limits.get("max_turns"), config.MAX_TURNS)),
            timeout_s=_number(limits.get("timeout_s"), config.TIMEOUT_S),
            max_cost_usd=_number(
                limits.get("max_cost_usd"), config.MAX_COST_USD
            ),
        )


@dataclass
class Usage:
    turns: int = 0
    cost_usd: float = 0.0
    input_tokens: int = 0
    output_tokens: int = 0

    def add(self, message: ChatMessage) -> None:
        """Accumulate the usage block attached to one assistant message."""
        usage = message.get("_usage") or {}
        self.turns += 1
        self.input_tokens += int(
            _number(usage.get("prompt_tokens", usage.get("input_tokens")), 0.0)
        )
        self.output_tokens += int(
            _number(
                usage.get("completion_tokens", usage.get("output_tokens")), 0.0
            )
        )
        self.cost_usd += _number(
            usage.get("cost", usage.get("total_cost")), 0.0
        )


def check(limits: Limits, usage: Usage, elapsed_s: float) -> None:
    """Raise `LimitExceeded` if any budget is spent."""
    if usage.turns > limits.max_turns:
        raise LimitExceeded(
            f"turn budget spent: {usage.turns} > {limits.max_turns}"
        )
    if elapsed_s > limits.timeout_s:
        raise LimitExceeded(
            f"time budget spent: {elapsed_s:.0f}s > {limits.timeout_s:.0f}s"
        )
    if usage.cost_usd > limits.max_cost_usd:
        raise LimitExceeded(
            f"cost budget spent: ${usage.cost_usd:.4f} > "
            f"${limits.max_cost_usd:.4f}"
        )
