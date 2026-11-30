use ren::llm::framer::{apply_chunk, SseFramer, ToolCallAccumulator};
use ren::llm::ToolCall;
use serde_json::json;

#[test]
fn multibyte_utf8_split_across_chunks_is_preserved() {
    let mut framer = SseFramer::default();
    let frame = "data: 你好世界\n\n".as_bytes();

    // Split inside the second 3-byte character (bytes 10..11).
    let split = 10;
    assert!(framer.push(&frame[..split]).is_empty());
    let payloads = framer.push(&frame[split..]);

    assert_eq!(payloads, vec!["你好世界".to_string()]);
}

#[test]
fn frames_two_events_in_one_chunk() {
    let mut framer = SseFramer::default();
    let payloads = framer.push(b"data: first\n\ndata: second\n\n");
    assert_eq!(payloads, vec!["first".to_string(), "second".to_string()]);
}

#[test]
fn frame_split_across_chunks() {
    let mut framer = SseFramer::default();
    assert!(framer.push(b"data: hel").is_empty());
    assert!(framer.push(b"lo\n").is_empty());
    let payloads = framer.push(b"\n");
    assert_eq!(payloads, vec!["hello".to_string()]);
}

#[test]
fn crlf_framing() {
    let mut framer = SseFramer::default();
    assert!(framer.push(b"data: crlf\r\n\r").is_empty());
    let payloads = framer.push(b"\n");
    assert_eq!(payloads, vec!["crlf".to_string()]);
}

#[test]
fn multiple_data_lines_join_with_newline() {
    let mut framer = SseFramer::default();
    let payloads = framer.push(b"data: line one\ndata: line two\n\n");
    assert_eq!(payloads, vec!["line one\nline two".to_string()]);
}

#[test]
fn tool_call_accumulator_concatenates_by_index_and_keeps_content() {
    let mut content = String::new();
    let mut calls = ToolCallAccumulator::new();

    let chunks = [
        json!({"choices": [{"delta": {"content": "Let me "}}]}),
        json!({"choices": [{"delta": {"content": "check."}}]}),
        json!({"choices": [{"delta": {"tool_calls": [
            {"index": 0, "id": "call_a", "function": {"name": "read", "arguments": "{\"pa"}}
        ]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [
            {"index": 1, "id": "call_b", "function": {"name": "bash", "arguments": "{\"cmd\""}}
        ]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [
            {"index": 0, "function": {"arguments": "th\":\"x\"}"}}
        ]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [
            {"index": 1, "function": {"arguments": ":\"ls\"}"}}
        ]}}]}),
    ];

    for chunk in &chunks {
        apply_chunk(chunk, &mut content, &mut calls, None);
    }

    assert_eq!(content, "Let me check.");
    assert_eq!(
        calls.finish(),
        vec![
            ToolCall {
                id: "call_a".into(),
                name: "read".into(),
                arguments: r#"{"path":"x"}"#.into(),
            },
            ToolCall {
                id: "call_b".into(),
                name: "bash".into(),
                arguments: r#"{"cmd":"ls"}"#.into(),
            },
        ]
    );
}

#[test]
fn truncated_tool_call_arguments_are_kept_verbatim() {
    let mut content = String::new();
    let mut calls = ToolCallAccumulator::new();

    let chunks = [
        json!({"choices": [{"delta": {"tool_calls": [
            {"index": 0, "id": "call_1", "function": {"name": "read", "arguments": "{\"path\":\"src/ma"}}
        ]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [
            {"index": 0, "function": {"arguments": "in.rs\""}}
        ]}}]}),
    ];

    for chunk in &chunks {
        apply_chunk(chunk, &mut content, &mut calls, None);
    }

    // Deliberately missing the closing brace: parsing happens later in the loop.
    assert_eq!(
        calls.finish(),
        vec![ToolCall {
            id: "call_1".into(),
            name: "read".into(),
            arguments: r#"{"path":"src/main.rs""#.into(),
        }]
    );
}
