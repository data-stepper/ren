//! Provider-agnostic chat interface and the OpenAI-compatible streaming client.
//!
//! The loop owns turn state; this module owns transport, SSE framing, and the
//! tool-call accumulator. `framer` is byte-level so multi-byte UTF-8 split
//! across network chunks cannot corrupt text or tool arguments.

pub mod framer;
pub mod openrouter;

pub use openrouter::{
    parse_completion, AuthScheme, OpenRouterClient, Timeouts, API_KEY_ENV, API_URL_ENV,
    DEFAULT_API_URL, LEGACY_API_KEY_ENV,
};

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq)]
pub struct ToolSchema {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessage {
    pub role: String,
    pub content: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub tool_call_id: Option<String>,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".into(),
            content: Some(content.into()),
            tool_calls: Vec::new(),
            tool_call_id: None,
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".into(),
            content: Some(content.into()),
            tool_calls: Vec::new(),
            tool_call_id: None,
        }
    }

    pub fn assistant(content: impl Into<String>, tool_calls: Vec<ToolCall>) -> Self {
        let content = content.into();
        Self {
            role: "assistant".into(),
            content: if content.is_empty() {
                None
            } else {
                Some(content)
            },
            tool_calls,
            tool_call_id: None,
        }
    }

    pub fn tool(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: "tool".into(),
            content: Some(content.into()),
            tool_calls: Vec::new(),
            tool_call_id: Some(tool_call_id.into()),
        }
    }

    pub fn to_json(&self) -> Value {
        let mut obj = json!({ "role": self.role });
        if let Some(content) = &self.content {
            obj["content"] = json!(content);
        }
        if !self.tool_calls.is_empty() {
            obj["tool_calls"] = json!(self
                .tool_calls
                .iter()
                .map(|call| {
                    json!({
                        "id": call.id,
                        "type": "function",
                        "function": { "name": call.name, "arguments": call.arguments }
                    })
                })
                .collect::<Vec<_>>());
        }
        if let Some(id) = &self.tool_call_id {
            obj["tool_call_id"] = json!(id);
        }
        obj
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Usage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
}

#[derive(Debug, Clone, Default)]
pub struct ChatResponse {
    pub content: String,
    pub tool_calls: Vec<ToolCall>,
    pub usage: Option<Usage>,
}

#[derive(Clone)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<ChatMessage>,
    pub tools: Vec<ToolSchema>,
    pub temperature: f32,
    pub on_reset: Option<ResetFn>,
}

pub type DeltaFn = Arc<dyn Fn(&str) + Send + Sync>;
pub type ResetFn = Arc<dyn Fn() + Send + Sync>;

#[async_trait]
pub trait ChatClient: Send + Sync {
    async fn chat(
        &self,
        request: ChatRequest,
        on_delta: Option<DeltaFn>,
    ) -> anyhow::Result<ChatResponse>;
}

/// Deterministic client for tests and offline runs.
pub struct ScriptedClient {
    responses: std::sync::Mutex<std::collections::VecDeque<ChatResponse>>,
}

impl ScriptedClient {
    pub fn new(responses: Vec<ChatResponse>) -> Self {
        Self {
            responses: std::sync::Mutex::new(responses.into()),
        }
    }

    pub fn from_tool_calls(calls: Vec<Vec<ToolCall>>) -> Self {
        Self::new(
            calls
                .into_iter()
                .map(|tool_calls| ChatResponse {
                    content: String::new(),
                    tool_calls,
                    usage: None,
                })
                .collect(),
        )
    }
}

#[async_trait]
impl ChatClient for ScriptedClient {
    async fn chat(
        &self,
        _request: ChatRequest,
        _on_delta: Option<DeltaFn>,
    ) -> anyhow::Result<ChatResponse> {
        let mut responses = self.responses.lock().unwrap();
        responses
            .pop_front()
            .ok_or_else(|| anyhow::anyhow!("scripted client ran out of responses"))
    }
}
