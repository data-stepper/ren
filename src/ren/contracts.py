"""The shapes that cross module and model boundaries.

Two families live here: the OpenAI chat and tool-schema shapes the loop
exchanges with the model, and the frozen JSON contracts (Entry, Task, Report).
Wire shapes are `total=False` because they arrive untrusted and are validated
before use; the validated dataclasses live in their owning modules. This
module defines types only and executes no behavior.
"""

from __future__ import annotations

from collections.abc import Callable
from typing import Literal, Protocol, TypedDict

# --- JSON ------------------------------------------------------------------


type JsonScalar = None | bool | int | float | str
type JsonValue = JsonScalar | list[JsonValue] | dict[str, JsonValue]


# --- chat and tools --------------------------------------------------------


type ChatRole = Literal["system", "user", "assistant", "tool"]


class FunctionCall(TypedDict):
    name: str
    arguments: str


class ToolCall(TypedDict):
    id: str
    type: Literal["function"]
    function: FunctionCall


class ToolCallSlot(TypedDict):
    """A tool call reassembled from streamed deltas, before `ToolCall`."""

    id: str
    name: str
    arguments: str


class Usage(TypedDict, total=False):
    prompt_tokens: int
    completion_tokens: int
    input_tokens: int
    output_tokens: int
    cost: float
    total_cost: float


class ChatMessage(TypedDict, total=False):
    role: ChatRole
    content: str
    tool_calls: list[ToolCall]
    tool_call_id: str
    _usage: Usage


type ParameterType = Literal[
    "string", "number", "integer", "object", "array", "boolean", "null"
]


class ParameterSpec(TypedDict):
    type: ParameterType


class ToolParameters(TypedDict):
    type: Literal["object"]
    properties: dict[str, ParameterSpec]
    required: list[str]


class FunctionSchema(TypedDict):
    name: str
    description: str
    parameters: ToolParameters


class ToolSchema(TypedDict):
    type: Literal["function"]
    function: FunctionSchema


type TextCallback = Callable[[str], None]


class ChatFn(Protocol):
    """The one seam the loop calls the model through. Tests inject a fake."""

    async def __call__(
        self,
        messages: list[ChatMessage],
        tools: list[ToolSchema] | None = None,
        *,
        on_text: TextCallback | None = None,
        model: str | None = None,
        temperature: float = 0.0,
        max_retries: int = 3,
    ) -> ChatMessage: ...


class AskFn(Protocol):
    """The one seam the loop asks the human through."""

    async def __call__(self, question: str, options: list[str]) -> str: ...


# --- task ------------------------------------------------------------------


type CriterionType = Literal[
    "command", "artifact", "statement", "absence", "budget"
]


class CriterionDict(TypedDict, total=False):
    id: str
    type: CriterionType
    # command
    cmd: str
    cwd: str
    # command and artifact
    expect: dict[str, JsonValue]
    # artifact
    path: str
    # statement and absence
    text: str
    evidence_rule: str
    # budget
    metric: str
    bound: int


class ToolsGrant(TypedDict, total=False):
    allow: list[str]
    bash: list[str]
    roots: list[str]


class LimitsDict(TypedDict, total=False):
    max_turns: int
    timeout_s: float
    max_cost_usd: float
    max_lines_written: int
    max_files_touched: int


class TaskDict(TypedDict, total=False):
    id: str
    title: str
    intent: str
    criteria: list[CriterionDict]
    out_of_scope: list[str]
    tools: ToolsGrant
    limits: LimitsDict
    inputs: list[str]
    outputs: list[str]
    depends_on: list[str]


# --- memory ----------------------------------------------------------------


type EntryKind = Literal[
    "fact",
    "decision",
    "constraint",
    "convention",
    "term",
    "gotcha",
    "question",
    "task",
    "plan",
]
type EntryStatus = Literal["proposed", "verified", "superseded"]


class Provenance(TypedDict, total=False):
    source: str


class EntryDict(TypedDict, total=False):
    key: str
    kind: EntryKind
    value: str
    provenance: Provenance
    status: EntryStatus
    supersedes: str | None
    updated: float


class JournalEntry(TypedDict, total=False):
    op: Literal["write", "supersede", "verify"]
    key: str
    kind: EntryKind
    by: str


class KeyInfo(TypedDict):
    key: str
    kind: EntryKind
    chars: int
    status: EntryStatus


class SearchHit(TypedDict):
    key: str
    kind: EntryKind
    excerpt: str


# --- reports ---------------------------------------------------------------


type ReportStatus = Literal["done", "blocked", "failed", "ok"]
type Verdict = Literal["pass", "fail", "unknown"]
type BlockerReason = Literal[
    "criterion_wrong", "plan_wrong", "env_broken", "needs_human"
]


class CriterionResult(TypedDict, total=False):
    id: str
    verdict: Verdict
    evidence: str


class Blocker(TypedDict, total=False):
    criterion: str
    reason: BlockerReason
    hypothesis: str
    tried: str
    evidence: str


class ReportDict(TypedDict, total=False):
    status: ReportStatus
    criteria_results: list[CriterionResult]
    task_id: str
    kind: str
    error: str
    blocker: Blocker


class PlanSummary(TypedDict):
    phase: str
    tasks: dict[str, str]
    verified: list[str]


class ContractSchemas(TypedDict):
    Entry: dict[str, JsonValue]
    Task: dict[str, JsonValue]
    CuratorReport: dict[str, JsonValue]
    ActorReport: dict[str, JsonValue]


# --- observability ---------------------------------------------------------


class TraceEvent(TypedDict, total=False):
    seq: int
    ts: float
    kind: str
    phase: str
    label: str
    turn: str
    step: int
    name: str
    status: str
    duration_ms: int
    result: str
    task: str
    args_preview: str
    result_preview: str
    n_messages: int
    message: ChatMessage
