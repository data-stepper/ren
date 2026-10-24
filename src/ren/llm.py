"""Async streaming client for the OpenRouter HTTPS API.

OpenAI-style chat completions with function calling. Streaming is done
manually over httpx so text can be rendered as it arrives.
"""

from __future__ import annotations

import asyncio
import json
from typing import cast

import httpx

from ren import config
from ren.contracts import (
    ChatMessage,
    FunctionCall,
    JsonValue,
    TextCallback,
    ToolCall,
    ToolCallSlot,
    ToolSchema,
    Usage,
)


class LLMError(RuntimeError):
    """A model call failed after retries, or returned a non-retryable status."""


def _error_message(status: int, body: str) -> str:
    """Bound the HTTP body to `LLM_ERROR_MAX_CHARS` and prefix the status."""
    return f"HTTP {status}: {body[: config.LLM_ERROR_MAX_CHARS]}"


def _headers() -> dict[str, str]:
    """The request headers. The API key comes from config."""
    return {
        "Authorization": f"Bearer {config.api_key()}",
        "Content-Type": "application/json",
    }


def apply_chunk(
    chunk: dict[str, JsonValue],
    content: list[str],
    tool_calls: dict[int, ToolCallSlot],
    on_text: TextCallback | None,
) -> None:
    """Accumulate one streamed SSE chunk into `content` and `tool_calls`."""
    choices = chunk.get("choices")
    if not isinstance(choices, list) or not choices:
        return
    first = choices[0]
    if not isinstance(first, dict):
        return
    delta = first.get("delta")
    if not isinstance(delta, dict):
        return
    text = delta.get("content")
    if isinstance(text, str) and text:
        content.append(text)
        if on_text is not None:
            on_text(text)
    calls = delta.get("tool_calls")
    if not isinstance(calls, list):
        return
    for call in calls:
        if not isinstance(call, dict):
            continue
        index = call.get("index")
        if not isinstance(index, int) or isinstance(index, bool):
            index = 0
        slot = tool_calls.setdefault(
            index, ToolCallSlot(id="", name="", arguments="")
        )
        call_id = call.get("id")
        if isinstance(call_id, str) and call_id:
            slot["id"] = call_id
        function = call.get("function")
        if isinstance(function, dict):
            name = function.get("name")
            if isinstance(name, str) and name:
                slot["name"] = name
            arguments = function.get("arguments")
            if isinstance(arguments, str):
                slot["arguments"] += arguments


async def stream_chat(
    messages: list[ChatMessage],
    tools: list[ToolSchema] | None = None,
    *,
    on_text: TextCallback | None = None,
    model: str | None = None,
    temperature: float = 0.0,
    max_retries: int = 3,
) -> ChatMessage:
    """One streaming completion. Returns an assistant message dict."""
    payload: dict[str, JsonValue] = {
        "model": model or config.model(),
        "messages": cast(JsonValue, messages),
        "temperature": temperature,
        "stream": True,
        "stream_options": {"include_usage": True},
    }
    if tools:
        payload["tools"] = cast(JsonValue, tools)
    last_error: Exception | None = None
    for attempt in range(max_retries + 1):
        try:
            return await _stream_once(payload, on_text)
        except httpx.HTTPStatusError as exc:
            status = exc.response.status_code
            if status != 429 and status < 500:
                raise LLMError(
                    _error_message(status, exc.response.text)
                ) from exc
            last_error = exc
        except httpx.HTTPError as exc:
            last_error = exc
        if attempt < max_retries:
            await asyncio.sleep(0.5 * (2**attempt))
    raise LLMError(
        f"model call failed after {max_retries + 1} tries: {last_error}"
    )


async def _stream_once(
    payload: dict[str, JsonValue], on_text: TextCallback | None
) -> ChatMessage:
    """One streaming request. Raises `httpx` errors for the caller."""
    content: list[str] = []
    tool_calls: dict[int, ToolCallSlot] = {}
    usage: Usage = {}
    async with httpx.AsyncClient(timeout=config.TIMEOUT_S) as client:
        async with client.stream(
            "POST", config.API_URL, headers=_headers(), json=payload
        ) as response:
            response.raise_for_status()
            async for line in response.aiter_lines():
                if not line.startswith("data:"):
                    continue
                data = line[len("data:") :].strip()
                if not data or data == "[DONE]":
                    continue
                try:
                    chunk = json.loads(data)
                except json.JSONDecodeError:
                    continue
                if not isinstance(chunk, dict):
                    continue
                raw_usage = chunk.get("usage")
                if isinstance(raw_usage, dict):
                    usage = cast(Usage, raw_usage)
                apply_chunk(chunk, content, tool_calls, on_text)
    message = ChatMessage(role="assistant", content="".join(content))
    if tool_calls:
        message["tool_calls"] = [
            ToolCall(
                id=slot["id"],
                type="function",
                function=FunctionCall(
                    name=slot["name"], arguments=slot["arguments"]
                ),
            )
            for _, slot in sorted(tool_calls.items())
        ]
    if usage:
        message["_usage"] = usage
    return message
