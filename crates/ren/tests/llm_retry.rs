use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use futures_util::stream;
use ren::llm::{ChatClient, ChatMessage, ChatRequest, OpenRouterClient, ResetFn, Timeouts};

#[derive(Clone)]
struct ServerState {
    calls: Arc<AtomicUsize>,
}

async fn serve(app: Router) -> std::net::SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    addr
}

fn request(model: &str, on_reset: Option<ResetFn>) -> ChatRequest {
    ChatRequest {
        model: model.to_string(),
        messages: vec![ChatMessage::user("hello")],
        tools: Vec::new(),
        temperature: 0.0,
        on_reset,
    }
}

async fn retry_handler(State(state): State<ServerState>) -> Response {
    let call = state.calls.fetch_add(1, Ordering::SeqCst);
    if call == 0 {
        let chunks = stream::unfold(0u8, |index| async move {
            match index {
                0 => Some((
                    Ok::<Bytes, std::io::Error>(Bytes::from_static(
                        b"data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n",
                    )),
                    1,
                )),
                1 => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    Some((
                        Err(std::io::Error::new(
                            std::io::ErrorKind::ConnectionReset,
                            "boom",
                        )),
                        2,
                    ))
                }
                _ => None,
            }
        });
        return Response::new(Body::from_stream(chunks));
    }

    let chunks: Vec<Result<Bytes, std::io::Error>> = vec![
        Ok(Bytes::from_static(
            b"data: {\"choices\":[{\"delta\":{\"content\":\"done\"}}]}\n\n",
        )),
        Ok(Bytes::from_static(b"data: [DONE]\n\n")),
    ];
    Response::new(Body::from_stream(stream::iter(chunks)))
}

async fn slow_handler(State(state): State<ServerState>) -> Response {
    state.calls.fetch_add(1, Ordering::SeqCst);
    let chunks = stream::unfold(0u32, |index| async move {
        if index > 6 {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        let chunk: Result<Bytes, std::io::Error> = if index < 6 {
            Ok(Bytes::from_static(
                b"data: {\"choices\":[{\"delta\":{\"content\":\"x\"}}]}\n\n",
            ))
        } else {
            Ok(Bytes::from_static(b"data: [DONE]\n\n"))
        };
        Some((chunk, index + 1))
    });
    Response::new(Body::from_stream(chunks))
}

#[tokio::test]
async fn retries_mid_stream_failure_and_resets() {
    let calls = Arc::new(AtomicUsize::new(0));
    let app = Router::new()
        .route("/", post(retry_handler))
        .with_state(ServerState {
            calls: calls.clone(),
        });
    let addr = serve(app).await;

    let resets = Arc::new(AtomicUsize::new(0));
    let reset_counter = resets.clone();
    let on_reset: ResetFn = Arc::new(move || {
        reset_counter.fetch_add(1, Ordering::SeqCst);
    });

    let client = OpenRouterClient::new_with_timeouts(
        "test-key",
        format!("http://{addr}/"),
        Timeouts {
            connect: Duration::from_secs(1),
            read: Duration::from_secs(5),
            idle: Duration::from_secs(5),
            total: Duration::from_secs(10),
        },
    );

    let response = client
        .chat(request("test-model", Some(on_reset)), None)
        .await
        .expect("stream retry should succeed");

    assert!(
        response.content.contains("done"),
        "got: {:?}",
        response.content
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(resets.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn slow_stream_within_read_timeout_succeeds() {
    let calls = Arc::new(AtomicUsize::new(0));
    let app = Router::new()
        .route("/", post(slow_handler))
        .with_state(ServerState {
            calls: calls.clone(),
        });
    let addr = serve(app).await;

    let client = OpenRouterClient::new_with_timeouts(
        "test-key",
        format!("http://{addr}/"),
        Timeouts {
            connect: Duration::from_secs(1),
            read: Duration::from_secs(2),
            idle: Duration::from_secs(5),
            total: Duration::from_secs(10),
        },
    );

    let response = client
        .chat(request("test-model", None), None)
        .await
        .expect("slow stream should succeed");

    assert_eq!(response.content, "xxxxxx");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}
