//! AC2: OpenAI chat-completions spec conformance.
//!
//! All tests are offline: request serialization is observed by pointing the
//! client at a localhost axum server that captures the JSON body, and response
//! parsing is exercised through the pure `parse_completion` function.

use std::sync::{Arc, Mutex};

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use futures_util::stream;
use ren::llm::{
    parse_completion, AuthScheme, ChatClient, ChatMessage, ChatRequest, OpenRouterClient,
    ToolSchema, API_KEY_ENV, API_URL_ENV, DEFAULT_API_URL, LEGACY_API_KEY_ENV,
};
use serde_json::{json, Value};

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Option<Value>>>);

async fn capture_handler(State(capture): State<Capture>, body: Bytes) -> Response {
    *capture.0.lock().unwrap() = Some(serde_json::from_slice(&body).expect("request body is JSON"));
    let chunks: Vec<Result<Bytes, std::io::Error>> = vec![
        Ok(Bytes::from_static(
            b"data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n",
        )),
        Ok(Bytes::from_static(b"data: [DONE]\n\n")),
    ];
    Response::new(Body::from_stream(stream::iter(chunks)))
}

async fn serve(app: Router) -> std::net::SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    addr
}

fn sample_request() -> ChatRequest {
    ChatRequest {
        model: "test/model".into(),
        messages: vec![ChatMessage::system("be terse"), ChatMessage::user("hi")],
        tools: vec![ToolSchema {
            name: "get_weather".into(),
            description: "Get the weather".into(),
            parameters: json!({"type": "object", "properties": {"city": {"type": "string"}}}),
        }],
        temperature: 0.0,
        on_reset: None,
    }
}

/// 1. Request serialization conforms to the OpenAI chat-completions spec.
#[tokio::test]
async fn request_serialization_matches_openai_spec() {
    let capture = Capture::default();
    let app = Router::new()
        .route("/", post(capture_handler))
        .with_state(capture.clone());
    let addr = serve(app).await;

    OpenRouterClient::new("k", format!("http://{addr}/"))
        .chat(sample_request(), None)
        .await
        .expect("request should succeed");

    let body = capture.0.lock().unwrap().clone().expect("captured body");

    // Exact top-level key set: no OpenRouter-only field is required or emitted.
    let mut keys: Vec<&str> = body
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "messages",
            "model",
            "stream",
            "temperature",
            "tool_choice",
            "tools"
        ]
    );

    assert_eq!(body["model"], json!("test/model"));
    assert_eq!(body["stream"], json!(true));

    // messages: each carries `role` and `content`.
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["role"], json!("system"));
    assert_eq!(messages[0]["content"], json!("be terse"));
    assert_eq!(messages[1]["role"], json!("user"));
    assert_eq!(messages[1]["content"], json!("hi"));

    // tools: `type: "function"` plus `function.{name,description,parameters}`.
    let tools = body["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["type"], json!("function"));
    assert_eq!(tools[0]["function"]["name"], json!("get_weather"));
    assert_eq!(
        tools[0]["function"]["description"],
        json!("Get the weather")
    );
    assert_eq!(tools[0]["function"]["parameters"]["type"], json!("object"));
    assert_eq!(body["tool_choice"], json!("auto"));
}

/// 2. Non-streaming response parsing into the right fields.
#[test]
fn parses_non_streaming_completion() {
    // `finish_reason` is present in the wire payload; `ChatResponse` has no
    // field for it, so we only assert it does not break parsing.
    let body = r#"{
        "id": "chatcmpl-1",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "hello there"},
            "finish_reason": "stop"
        }],
        "usage": {"prompt_tokens": 11, "completion_tokens": 7, "total_tokens": 18}
    }"#;

    let response = parse_completion(body).expect("valid completion parses");
    assert_eq!(response.content, "hello there");
    assert!(response.tool_calls.is_empty());

    let usage = response.usage.expect("usage parsed");
    assert_eq!(usage.prompt_tokens, 11);
    assert_eq!(usage.completion_tokens, 7);
    assert_eq!(usage.total_tokens, 18);
}

/// 3. Tool-call response parsing into `ToolCall`.
#[test]
fn parses_tool_call_response() {
    let body = r#"{
        "choices": [{
            "message": {
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": "call_abc",
                    "type": "function",
                    "function": {"name": "get_weather", "arguments": "{\"city\":\"Paris\"}"}
                }]
            },
            "finish_reason": "tool_calls"
        }]
    }"#;

    let response = parse_completion(body).expect("tool-call completion parses");
    assert_eq!(response.content, "");
    assert_eq!(response.tool_calls.len(), 1);
    let call = &response.tool_calls[0];
    assert_eq!(call.id, "call_abc");
    assert_eq!(call.name, "get_weather");
    assert_eq!(call.arguments, "{\"city\":\"Paris\"}");
    assert!(response.usage.is_none());
}

/// 4. Error envelope surfaces the provider text as an `Err` (no panic).
#[test]
fn error_envelope_returns_err_with_provider_text() {
    let body = r#"{"error":{"message":"rate limited","type":"rate_limit_error","code":"429"}}"#;
    let error = parse_completion(body).expect_err("error envelope is an Err");
    let text = format!("{error:#}");
    assert!(text.contains("rate limited"), "got: {text}");
    assert!(text.contains("rate_limit_error"), "got: {text}");
    assert!(text.contains("429"), "got: {text}");
}

/// 5. Malformed bodies return `Err` and never panic.
#[test]
fn malformed_body_returns_err_without_panic() {
    assert!(parse_completion("not json").is_err());
    assert!(parse_completion("").is_err());
    assert!(parse_completion("{}").is_err()); // no choices[0]
    assert!(parse_completion(r#"{"choices":[]}"#).is_err());
}

/// 6. Auth scheme header rendering.
#[test]
fn auth_scheme_header_values() {
    assert_eq!(AuthScheme::Bearer.header_value("k"), "Bearer k");
    assert_eq!(AuthScheme::ApiKey.header_value("k"), "k");
    assert_eq!(AuthScheme::default(), AuthScheme::Bearer);
}

/// 7. Configurability: documented constants and `from_env` honoring an
/// explicit non-empty `api_url` (observed via a localhost capture server).
#[tokio::test]
async fn configuration_constants_and_from_env() {
    assert_eq!(
        DEFAULT_API_URL,
        "https://openrouter.ai/api/v1/chat/completions"
    );
    assert_eq!(API_URL_ENV, "REN_API_URL");
    assert_eq!(API_KEY_ENV, "REN_API_KEY");
    assert_eq!(LEGACY_API_KEY_ENV, "OPENROUTER_API_KEY");

    let capture = Capture::default();
    let app = Router::new()
        .route("/", post(capture_handler))
        .with_state(capture.clone());
    let addr = serve(app).await;

    std::env::set_var(API_KEY_ENV, "test-key");
    let client = OpenRouterClient::from_env(&format!("http://{addr}/"))
        .expect("from_env with explicit url and key");
    client
        .chat(sample_request(), None)
        .await
        .expect("request should succeed");

    // The explicit api_url was used: the local server received the request.
    assert!(capture.0.lock().unwrap().is_some());
}
