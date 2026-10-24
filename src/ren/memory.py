"""The memory store: the agent's entire window onto the repository.

A hierarchical key -> value store held in RAM for the duration of one run. Not
a file, not a vector store, not a prompt: a dictionary with rules. Keys are
always visible; values are read on demand; values are passed by reference (a
filtered view), never copied. Every write is capped, provenance-checked, and
deduplicated.
"""

from __future__ import annotations

import time
from dataclasses import dataclass, field
from difflib import SequenceMatcher

from ren import config
from ren.contracts import (
    EntryDict,
    EntryKind,
    EntryStatus,
    JournalEntry,
    KeyInfo,
    Provenance,
    SearchHit,
)

KINDS: tuple[EntryKind, ...] = (
    "fact",
    "decision",
    "constraint",
    "convention",
    "term",
    "gotcha",
    "question",
    "task",
    "plan",
)
STATUSES: tuple[EntryStatus, ...] = ("proposed", "verified", "superseded")

# A near-duplicate is a value at least this similar to a live one.
DUP_RATIO = 0.9


class MemoryRuleError(Exception):
    """A write violated a mechanical memory rule. Surfaced to the agent."""


@dataclass
class Entry:
    key: str
    kind: EntryKind
    value: str
    provenance: Provenance
    status: EntryStatus = "proposed"
    supersedes: str | None = None
    updated: float = field(default_factory=time.time)

    def to_dict(self) -> EntryDict:
        """Render the entry as a JSON-ready record."""
        return EntryDict(
            key=self.key,
            kind=self.kind,
            value=self.value,
            provenance=self.provenance,
            status=self.status,
            supersedes=self.supersedes,
            updated=self.updated,
        )


class MemoryView:
    """A filtered read window over a `MemoryStore`. Writes go to the store."""

    def __init__(self, store: MemoryStore, visible: set[str]) -> None:
        self._store = store
        self._visible = visible

    def keys(self) -> list[KeyInfo]:
        """The table of contents, filtered to the keys this view may see."""
        return [
            info for info in self._store.keys() if info["key"] in self._visible
        ]

    def read(self, key: str) -> Entry:
        """Read a visible entry, or raise `KeyError`."""
        if key not in self._visible:
            raise KeyError(key)
        return self._store.read(key)

    def search(
        self, substring: str, limit: int = 8, excerpt: int = 200
    ) -> list[SearchHit]:
        """Search, keeping only hits the view may see."""
        hits = self._store.search(substring, limit=len(self._visible) or 1)
        return [hit for hit in hits if hit["key"] in self._visible][:limit]

    def write(
        self,
        key: str,
        kind: EntryKind,
        value: str,
        provenance: Provenance | str,
        supersedes: str | None = None,
    ) -> Entry:
        """Write through to the real store."""
        return self._store.write(key, kind, value, provenance, supersedes)


class MemoryStore:
    """The only durable-in-run place knowledge lives. Bounded in size."""

    def __init__(
        self,
        *,
        max_value_chars: int | None = None,
        max_entries: int | None = None,
        max_task_entries: int | None = None,
    ) -> None:
        self.max_value_chars = max_value_chars or config.MEMORY_MAX_VALUE_CHARS
        self.max_entries = max_entries or config.MEMORY_MAX_ENTRIES
        self.max_task_entries = (
            max_task_entries or config.MEMORY_MAX_TASK_ENTRIES
        )
        self._entries: dict[str, Entry] = {}
        self._journal: list[JournalEntry] = []

    def keys(self) -> list[KeyInfo]:
        """The table of contents: key, kind, size, status. Never values."""
        return [
            KeyInfo(
                key=entry.key,
                kind=entry.kind,
                chars=len(entry.value),
                status=entry.status,
            )
            for entry in self._entries.values()
        ]

    def read(self, key: str) -> Entry:
        """Read one entry, or raise `KeyError`."""
        try:
            return self._entries[key]
        except KeyError:
            raise KeyError(key) from None

    def search(
        self, substring: str, limit: int = 8, excerpt: int = 200
    ) -> list[SearchHit]:
        """Case-insensitive search over values, with an excerpt per hit."""
        needle = substring.lower()
        hits: list[SearchHit] = []
        for entry in self._entries.values():
            index = entry.value.lower().find(needle)
            if index < 0:
                continue
            start = max(0, index - excerpt // 2)
            text = entry.value[start : start + excerpt]
            hits.append(SearchHit(key=entry.key, kind=entry.kind, excerpt=text))
            if len(hits) >= limit:
                break
        return hits

    def journal(self) -> list[JournalEntry]:
        """A copy of the write journal."""
        return list(self._journal)

    def write(
        self,
        key: str,
        kind: EntryKind,
        value: str,
        provenance: Provenance | str,
        supersedes: str | None = None,
    ) -> Entry:
        """Write one entry, enforcing every cap.

        Raises `MemoryRuleError` on a violation.
        """
        record: Provenance = (
            {"source": provenance}
            if isinstance(provenance, str)
            else provenance
        )
        if not key:
            raise MemoryRuleError("entry needs a key")
        if kind not in KINDS:
            raise MemoryRuleError(f"unknown kind {kind!r}")
        if not value:
            raise MemoryRuleError("entry needs a value")
        if len(value) > self.max_value_chars:
            raise MemoryRuleError(
                f"value is {len(value)} chars; cap is {self.max_value_chars}"
            )
        if not record.get("source"):
            raise MemoryRuleError("entry needs a provenance source")
        is_new = key not in self._entries
        if is_new and len(self._entries) >= self.max_entries:
            raise MemoryRuleError(
                f"entry budget reached: {len(self._entries)} >= "
                f"{self.max_entries}"
            )
        if is_new and key.startswith("task."):
            if self._task_entry_count() >= self.max_task_entries:
                raise MemoryRuleError(
                    f"task entry budget reached: {self.max_task_entries}"
                )
        if kind not in ("task", "plan"):
            duplicate = self._duplicate_of(key, value)
            if duplicate is not None and supersedes != duplicate:
                raise MemoryRuleError(
                    f"near-duplicate of {duplicate!r}; "
                    f"set supersedes={duplicate!r}"
                )
        if supersedes and supersedes in self._entries:
            self._entries[supersedes].status = "superseded"
            self._journal.append(JournalEntry(op="supersede", key=supersedes))
        entry = Entry(
            key=key,
            kind=kind,
            value=value,
            provenance=record,
            supersedes=supersedes,
        )
        self._entries[key] = entry
        self._journal.append(JournalEntry(op="write", key=key, kind=kind))
        return entry

    def verify(self, key: str) -> Entry:
        """Promote a proposed entry. Only a curator may call this."""
        entry = self.read(key)
        entry.status = "verified"
        self._journal.append(
            JournalEntry(op="verify", key=key, kind=entry.kind)
        )
        return entry

    def subset(self, prefixes: list[str]) -> MemoryView:
        """A sub-agent's window: global keys visible, values restricted."""
        if not prefixes:
            visible = set(self._entries)
        else:
            visible = {
                key
                for key in self._entries
                if not key.startswith("task.")
                or any(
                    key == prefix or key.startswith(prefix + ".")
                    for prefix in prefixes
                )
            }
        return MemoryView(self, visible)

    def _task_entry_count(self) -> int:
        """The number of entries whose key starts with `task.`."""
        return sum(1 for key in self._entries if key.startswith("task."))

    def _duplicate_of(self, key: str, value: str) -> str | None:
        """The key of a live near-duplicate, or None."""
        needle = " ".join(value.lower().split())
        for other_key, other in self._entries.items():
            if other_key == key or other.status == "superseded":
                continue
            candidate = " ".join(other.value.lower().split())
            if SequenceMatcher(None, needle, candidate).ratio() >= DUP_RATIO:
                return other_key
        return None
