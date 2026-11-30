//! OpenAI-compatible streaming chat client.
//!
//! The wire format is the OpenAI chat-completions API, so the same client
//! works against OpenRouter, OpenAI, and any other OpenAI-compatible provider.
//! The endpoint, API key, and auth header scheme are all configurable; the
//! defaults preserve the original OpenRouter behavior.

use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use futures_util::StreamExt;
use serde_json::{json, Value};

use super::framer::{apply_chunk, SseFramer, ToolCallAccumulator};
use super::{ChatClient, ChatRequest, ChatResponse, DeltaFn, ToolCall, Usage};

/// Maximum number of attempts (initial request plus up to three retries).
const MAX_ATTEMPTS: u32 = 4;
/// Cap on error bodies surfaced in `bail!` messages.
const MAX_ERROR_BODY: usize = 500;

/// Default OpenAI-compatible chat-completions endpoint (OpenRouter).
pub const DEFAULT_API_URL: &str = "https://openrouter.ai/api/v1/chat/completions";
/// Environment variable holding the API key. `OPENROUTER_API_KEY` is the
/// historical name; `REN_API_KEY` is the provider-agnostic alias.
pub const API_KEY_ENV: &str = "REN_API_KEY";
/// Legacy environment variable holding the API key.
pub const LEGACY_API_KEY_ENV: &str = "OPENROUTER_API_KEY";
/// Environment variable overriding the chat-completions endpoint.
pub const API_URL_ENV: &str = "REN_API_URL";

/// How the API key is presented to the provider.
///
/// `Bearer` is the OpenAI/OpenRouter default; `ApiKey` sends the key verbatim
/// in the `Authorization` header for providers that expect that.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AuthScheme {
    #[default]
    Bearer,
    ApiKey,
}

impl AuthScheme {
    /// Render the `Authorization` header value for `api_key`.
    pub fn header_value(self, api_key: &str) -> String {
        match self {
            AuthScheme::Bearer => format!("Bearer {api_key}"),
            AuthScheme::ApiKey => api_key.to_string(),
        }
    }
}

/// Per-connection and per-request timeouts for the HTTP client.
#[derive(Debug, Clone, Copy)]
pub struct Timeouts {
    pub connect: Duration,
    pub read: Duration,
    pub idle: Duration,
    pub total: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(30),
            read: Duration::from_secs(120),
            idle: Duration::from_secs(30),
            total: Duration::from_secs(30 * 60),
        }
    }
}

pub struct OpenRouterClient {
    api_key: String,
    api_url: String,
    auth_scheme: AuthScheme,
    timeouts: Timeouts,
}

impl OpenRouterClient {
    pub fn new(api_key: impl Into<String>, api_url: impl Into<String>) -> Self {
        Self::new_with_timeouts(api_key, api_url, Timeouts::default())
    }

    pub fn new_with_timeouts(
        api_key: impl Into<String>,
        api_url: impl Into<String>,
        timeouts: Timeouts,
    ) -> Self {
        Self {
            api_key: api_key.into(),
            api_url: api_url.into(),
            auth_scheme: AuthScheme::default(),
            timeouts,
        }
    }

    pub fn with_timeouts(
        api_key: impl Into<String>,
        api_url: impl Into<String>,
        connect: Duration,
        idle: Duration,
        total: Duration,
    ) -> Self {
        Self::new_with_timeouts(
            api_key,
            api_url,
            Timeouts {
                connect,
                idle,
                total,
                ..Timeouts::default()
            },
        )
    }

    /// Override how the API key is presented in the `Authorization` header.
    pub fn with_auth_scheme(mut self, auth_scheme: AuthScheme) -> Self {
        self.auth_scheme = auth_scheme;
        self
    }

    /// Build a client from the environment, defaulting the endpoint to
    /// [`DEFAULT_API_URL`] when `api_url` is empty.
    ///
    /// The key is read from `REN_API_KEY`, falling back to the legacy
    /// `OPENROUTER_API_KEY`. The endpoint can be overridden with `REN_API_URL`.
    pub fn from_env(api_url: &str) -> Result<Self> {
        let api_key = std::env::var(API_KEY_ENV)
            .or_else(|_| std::env::var(LEGACY_API_KEY_ENV))
            .map_err(|_| {
                anyhow!(
                    "{API_KEY_ENV} (or {LEGACY_API_KEY_ENV}) environment variable is not set; \
                     set it to a valid API key for your OpenAI-compatible provider"
                )
            })?;
        if api_key.trim().is_empty() {
            bail!("{API_KEY_ENV} is set but empty");
        }
        let api_url = if api_url.trim().is_empty() {
            std::env::var(API_URL_ENV).unwrap_or_else(|_| DEFAULT_API_URL.to_string())
        } else {
            api_url.to_string()
        };
        Ok(Self::new(api_key, api_url))
    }

    fn request_body(&self, request: &ChatRequest) -> Value {
        let mut body = json!({
            "model": &request.model,
            "messages": request
                .messages
                .iter()
                .map(|message| message.to_json())
                .collect::<Vec<_>>(),
            "temperature": request.temperature,
            "stream": true,
        });

        if !request.tools.is_empty() {
            body["tools"] = json!(request
                .tools
                .iter()
                .map(|tool| {
                    json!({
                        "type": "function",
                        "function": {
                            "name": tool.name,
                            "description": tool.description,
                            "parameters": tool.parameters,
                        }
                    })
                })
                .collect::<Vec<_>>());
            body["tool_choice"] = json!("auto");
        }

        body
    }
}

#[async_trait]
impl ChatClient for OpenRouterClient {
    async fn chat(&self, request: ChatRequest, on_delta: Option<DeltaFn>) -> Result<ChatResponse> {
        let body = self.request_body(&request);
        let client = reqwest::Client::builder()
            .connect_timeout(self.timeouts.connect)
            .read_timeout(self.timeouts.read)
            .timeout(self.timeouts.total)
            .pool_idle_timeout(self.timeouts.idle)
            .build()
            .context("building OpenAI-compatible HTTP client")?;

        for attempt in 0..MAX_ATTEMPTS {
            let result = client
                .post(&self.api_url)
                .header(
                    "Authorization",
                    self.auth_scheme.header_value(&self.api_key),
                )
                .header("Content-Type", "application/json")
                .json(&body)
                .send()
                .await;

            match result {
                Ok(response) => {
                    let status = response.status();
                    if status.is_success() {
                        match consume_stream(response, on_delta.clone()).await {
                            Ok(response) => return Ok(response),
                            Err(error) => {
                                if attempt + 1 < MAX_ATTEMPTS {
                                    if let Some(reset) = &request.on_reset {
                                        reset();
                                    }
                                    tokio::time::sleep(backoff(attempt)).await;
                                    continue;
                                }
                                return Err(error).with_context(|| {
                                    format!(
                                        "OpenAI-compatible stream failed after {MAX_ATTEMPTS} attempts"
                                    )
                                });
                            }
                        }
                    }

                    let retryable = status == reqwest::StatusCode::TOO_MANY_REQUESTS
                        || status.is_server_error();
                    let text = response.text().await.unwrap_or_default();

                    if retryable && attempt + 1 < MAX_ATTEMPTS {
                        tokio::time::sleep(backoff(attempt)).await;
                        continue;
                    }

                    bail!(
                        "OpenAI-compatible request failed: status {}: {}",
                        status,
                        describe_error_body(&text)
                    );
                }
                Err(error) => {
                    if attempt + 1 < MAX_ATTEMPTS {
                        tokio::time::sleep(backoff(attempt)).await;
                        continue;
                    }
                    return Err(error).context("sending request to OpenAI-compatible provider");
                }
            }
        }

        bail!("OpenAI-compatible request failed after {MAX_ATTEMPTS} attempts")
    }
}

fn backoff(attempt: u32) -> Duration {
    Duration::from_millis(500 * 2u64.pow(attempt))
}

fn bounded_body(text: &str) -> String {
    let mut bounded: String = text.chars().take(MAX_ERROR_BODY).collect();
    if text.chars().count() > MAX_ERROR_BODY {
        bounded.push_str("...");
    }
    bounded
}

/// Render an error response body for a `bail!` message.
///
/// When the body is the OpenAI error envelope
/// `{"error": {"message", "type", "code"}}` the message/type/code are surfaced
/// explicitly; otherwise the (bounded) raw body is used.
fn describe_error_body(text: &str) -> String {
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        if let Some(error) = value.get("error") {
            let message = error
                .get("message")
                .and_then(|value| value.as_str())
                .unwrap_or("unknown error");
            let kind = error.get("type").and_then(|value| value.as_str());
            let code = error.get("code").and_then(|value| value.as_str());
            let mut rendered = message.to_string();
            if let Some(kind) = kind {
                rendered.push_str(&format!(" (type: {kind})"));
            }
            if let Some(code) = code {
                rendered.push_str(&format!(" (code: {code})"));
            }
            return rendered;
        }
    }
    bounded_body(text)
}

/// Parse a non-streaming OpenAI chat-completions response body.
///
/// Reads `choices[0].message.content`, `choices[0].message.tool_calls`, and
/// `usage.{prompt_tokens,completion_tokens,total_tokens}`. An OpenAI error
/// envelope is returned as an `Err` rather than a panic.
pub fn parse_completion(body: &str) -> Result<ChatResponse> {
    let value: Value = serde_json::from_str(body).context("decoding completion response")?;

    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(|value| value.as_str())
            .unwrap_or("unknown error");
        let kind = error
            .get("type")
            .and_then(|value| value.as_str())
            .unwrap_or("error");
        let code = error
            .get("code")
            .and_then(|value| value.as_str())
            .unwrap_or("unknown");
        bail!("provider error: {message} (type: {kind}, code: {code})");
    }

    let choice = value
        .get("choices")
        .and_then(|value| value.as_array())
        .and_then(|choices| choices.first())
        .context("completion response has no choices[0]")?;

    let message = choice.get("message");
    let content = message
        .and_then(|message| message.get("content"))
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_string();

    let mut tool_calls = Vec::new();
    if let Some(calls) = message
        .and_then(|message| message.get("tool_calls"))
        .and_then(|value| value.as_array())
    {
        for call in calls {
            let id = call
                .get("id")
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .to_string();
            let function = call.get("function");
            let name = function
                .and_then(|function| function.get("name"))
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .to_string();
            let arguments = function
                .and_then(|function| function.get("arguments"))
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .to_string();
            tool_calls.push(ToolCall {
                id,
                name,
                arguments,
            });
        }
    }

    Ok(ChatResponse {
        content,
        tool_calls,
        usage: parse_usage(&value),
    })
}

fn parse_usage(value: &Value) -> Option<Usage> {
    let usage = value.get("usage")?;
    let prompt = usage.get("prompt_tokens").and_then(|value| value.as_u64());
    let completion = usage
        .get("completion_tokens")
        .and_then(|value| value.as_u64());
    let total = usage.get("total_tokens").and_then(|value| value.as_u64());

    if prompt.is_none() && completion.is_none() && total.is_none() {
        return None;
    }

    Some(Usage {
        prompt_tokens: prompt.unwrap_or(0),
        completion_tokens: completion.unwrap_or(0),
        total_tokens: total.unwrap_or(0),
    })
}

async fn consume_stream(
    response: reqwest::Response,
    on_delta: Option<DeltaFn>,
) -> Result<ChatResponse> {
    let mut framer = SseFramer::new();
    let mut calls = ToolCallAccumulator::new();
    let mut content = String::new();
    let mut usage = None;
    let mut stream = response.bytes_stream();

    while let Some(chunk) = stream.next().await {
        let chunk = chunk.context("reading OpenRouter response stream")?;
        for payload in framer.push(&chunk) {
            if payload.trim() == "[DONE]" {
                continue;
            }

            let value: Value = serde_json::from_str(&payload).with_context(|| {
                format!(
                    "decoding OpenAI-compatible stream event: {}",
                    bounded_body(&payload)
                )
            })?;

            if let Some(parsed) = parse_usage(&value) {
                usage = Some(parsed);
            }

            apply_chunk(&value, &mut content, &mut calls, on_delta.as_ref());
        }
    }

    Ok(ChatResponse {
        content,
        tool_calls: calls.finish(),
        usage,
    })
}
