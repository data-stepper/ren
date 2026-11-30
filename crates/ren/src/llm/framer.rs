//! Byte-level SSE framing and OpenAI streamed tool-call accumulation.
//!
//! Framing operates on raw bytes so a multi-byte UTF-8 sequence split across
//! network chunks is never lossily decoded: we only turn a frame into a
//! `String` once a complete `\n\n` / `\r\n\r\n` boundary has been isolated.

use serde_json::Value;

use super::{DeltaFn, ToolCall};

/// Incremental Server-Sent Events framer driven by raw response chunks.
#[derive(Debug, Clone, Default)]
pub struct SseFramer {
    buf: Vec<u8>,
}

impl SseFramer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Append `chunk` and return the payload of every complete event it closes.
    ///
    /// Incomplete tails (including partial UTF-8 sequences) stay buffered for
    /// the next call.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(chunk);
        let mut payloads = Vec::new();
        while let Some((idx, sep_len)) = find_boundary(&self.buf) {
            let frame: Vec<u8> = self.buf[..idx].to_vec();
            self.buf.drain(..idx + sep_len);
            if let Some(payload) = frame_payload(&frame) {
                if !payload.is_empty() {
                    payloads.push(payload);
                }
            }
        }
        payloads
    }
}

/// Locate the earliest complete SSE frame boundary and its byte width.
fn find_boundary(buf: &[u8]) -> Option<(usize, usize)> {
    let mut i = 0;
    while i + 1 < buf.len() {
        if buf[i] == b'\n' && buf[i + 1] == b'\n' {
            return Some((i, 2));
        }
        if i + 3 < buf.len()
            && buf[i] == b'\r'
            && buf[i + 1] == b'\n'
            && buf[i + 2] == b'\r'
            && buf[i + 3] == b'\n'
        {
            return Some((i, 4));
        }
        i += 1;
    }
    None
}

/// Extract the joined `data:` fields from one complete frame.
fn frame_payload(frame: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(frame);
    let mut data = Vec::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some(rest) = line.strip_prefix("data:") {
            let rest = rest.strip_prefix(' ').unwrap_or(rest);
            data.push(rest);
        }
    }
    if data.is_empty() {
        None
    } else {
        Some(data.join("\n"))
    }
}

/// Accumulates streamed OpenAI tool-call deltas, keyed by `index`.
#[derive(Debug, Clone, Default)]
pub struct ToolCallAccumulator {
    calls: Vec<ToolCall>,
}

impl ToolCallAccumulator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Materialize the accumulated calls in index order.
    pub fn finish(&self) -> Vec<ToolCall> {
        self.calls.clone()
    }

    fn slot(&mut self, index: usize) -> &mut ToolCall {
        while self.calls.len() <= index {
            self.calls.push(ToolCall::default());
        }
        &mut self.calls[index]
    }
}

/// Apply one decoded OpenAI/OpenRouter streaming chunk.
///
/// Text deltas are appended to `content` and forwarded to `on_delta`; tool-call
/// fragments are accumulated by `index` (id/name typically arrive once, while
/// `arguments` concatenates verbatim).
pub fn apply_chunk(
    chunk: &Value,
    content: &mut String,
    calls: &mut ToolCallAccumulator,
    on_delta: Option<&DeltaFn>,
) {
    let Some(choices) = chunk.get("choices").and_then(|value| value.as_array()) else {
        return;
    };

    for choice in choices {
        let Some(delta) = choice.get("delta") else {
            continue;
        };

        if let Some(piece) = delta.get("content").and_then(|value| value.as_str()) {
            if !piece.is_empty() {
                content.push_str(piece);
                if let Some(handler) = on_delta {
                    handler(piece);
                }
            }
        }

        let Some(tool_calls) = delta.get("tool_calls").and_then(|value| value.as_array()) else {
            continue;
        };

        for tool_call in tool_calls {
            let index = tool_call
                .get("index")
                .and_then(|value| value.as_u64())
                .unwrap_or(0) as usize;
            let slot = calls.slot(index);

            if let Some(id) = tool_call.get("id").and_then(|value| value.as_str()) {
                if !id.is_empty() {
                    slot.id = id.to_string();
                }
            }

            if let Some(function) = tool_call.get("function") {
                if let Some(name) = function.get("name").and_then(|value| value.as_str()) {
                    if !name.is_empty() {
                        slot.name = name.to_string();
                    }
                }
                if let Some(arguments) = function.get("arguments").and_then(|value| value.as_str())
                {
                    slot.arguments.push_str(arguments);
                }
            }
        }
    }
}
