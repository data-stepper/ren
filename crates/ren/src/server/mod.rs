//! HTTP + WebSocket server and embedded frontend.

use std::sync::Arc;

use anyhow::{Context, Result};
use axum::{
    body::Bytes,
    extract::{
        ws::{Message, WebSocket},
        Path as AxumPath, Query, State, WebSocketUpgrade,
    },
    http::{header, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use futures_util::{SinkExt, StreamExt};
use ren_types::{
    ClientCommand, CreateTicketRequest, ErrorBody, EventKind, ProposalStatus, ServerMessage,
};
use rust_embed::RustEmbed;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::{broadcast, mpsc};
use tower_http::trace::TraceLayer;

use crate::agent::Runtime;
use crate::config::LoadedConfig;
use crate::store::Store;

#[derive(Clone)]
pub struct AppState {
    pub store: Arc<Store>,
    pub config: Arc<LoadedConfig>,
    pub runtime: Arc<Runtime>,
    pub events: broadcast::Sender<ServerMessage>,
}

#[derive(RustEmbed)]
#[folder = "../ren-web/dist"]
struct Assets;

pub async fn serve(state: AppState) -> Result<()> {
    let host = &state.config.workflow.server.host;
    let port = state.config.workflow.server.port;
    let listener = tokio::net::TcpListener::bind((host.as_str(), port))
        .await
        .with_context(|| format!("binding {host}:{port}"))?;
    let addr = listener.local_addr()?;
    let url = format!("http://{addr}");
    let server_file = state.config.ren_dir.join("server.json");
    let payload = json!({
        "pid": std::process::id(),
        "host": host,
        "port": addr.port(),
        "url": url,
    });
    std::fs::write(&server_file, serde_json::to_vec_pretty(&payload)?)?;

    println!("ren listening on {url}");
    if state.config.workflow.server.open_browser {
        let _ = open::that(&url);
    }

    let app = router(state);
    let result = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await;
    let _ = std::fs::remove_file(&server_file);
    result.context("serving http")?;
    Ok(())
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/api/health", get(health))
        .route("/api/board", get(board))
        .route("/api/tickets", post(create_ticket))
        .route("/api/tickets/{id}", get(get_ticket))
        .route("/api/tickets/{id}/events", get(get_events))
        .route("/api/tickets/{id}/stop", post(stop_ticket))
        .route("/api/tickets/{id}/reopen", post(reopen_ticket))
        .route("/ws", get(ws_handler))
        .fallback(static_handler)
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

async fn health() -> Json<serde_json::Value> {
    Json(json!({ "ok": true }))
}

async fn board(State(state): State<AppState>) -> Response {
    match state.store.board() {
        Ok(board) => Json(board).into_response(),
        Err(error) => internal(error),
    }
}

async fn create_ticket(
    State(state): State<AppState>,
    Json(request): Json<CreateTicketRequest>,
) -> Response {
    if request.title.trim().is_empty() {
        return bad_request("title is required");
    }
    if request.acceptance_criteria.is_empty()
        || request
            .acceptance_criteria
            .iter()
            .any(|criterion| criterion.text.trim().is_empty())
    {
        return bad_request("at least one non-empty acceptance criterion is required");
    }
    match state.store.create_ticket_with(
        request.title.trim(),
        &request.body,
        request.acceptance_criteria,
        request.priority,
        request.labels,
    ) {
        Ok(ticket) => {
            let _ = state.runtime.emit(
                ticket.id,
                None,
                EventKind::TicketCreated,
                json!({ "title": ticket.title }),
            );
            state.runtime.broadcast_board();
            let _ = state.runtime.start_ticket(ticket.id).await;
            (StatusCode::CREATED, Json(ticket)).into_response()
        }
        Err(error) => internal(error),
    }
}

async fn get_ticket(State(state): State<AppState>, AxumPath(id): AxumPath<i64>) -> Response {
    match state.store.ticket_view(id, 500) {
        Ok(Some(view)) => Json(view).into_response(),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(ErrorBody {
                error: "ticket not found".into(),
            }),
        )
            .into_response(),
        Err(error) => internal(error),
    }
}

#[derive(Debug, Deserialize)]
struct EventsQuery {
    #[serde(default)]
    after: Option<i64>,
}

async fn get_events(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<i64>,
    Query(query): Query<EventsQuery>,
) -> Response {
    match state.store.list_events(id, query.after.unwrap_or(0), 1_000) {
        Ok(events) => Json(events).into_response(),
        Err(error) => internal(error),
    }
}

#[derive(Debug, Default, Deserialize)]
struct StopBody {
    #[serde(default)]
    reason: Option<String>,
}

async fn stop_ticket(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<i64>,
    Json(body): Json<StopBody>,
) -> Response {
    match state.runtime.stop_ticket(id, body.reason.as_deref()) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(error) => internal(error),
    }
}

async fn reopen_ticket(State(state): State<AppState>, AxumPath(id): AxumPath<i64>) -> Response {
    match state.runtime.reopen_ticket(id).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(error) => internal(error),
    }
}

async fn ws_handler(ws: WebSocketUpgrade, State(state): State<AppState>) -> Response {
    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

async fn handle_socket(socket: WebSocket, state: AppState) {
    let (mut sink, mut stream) = socket.split();
    let (tx, mut rx) = mpsc::channel::<ServerMessage>(256);

    let writer = tokio::spawn(async move {
        while let Some(message) = rx.recv().await {
            let Ok(text) = serde_json::to_string(&message) else {
                continue;
            };
            if sink.send(Message::Text(text.into())).await.is_err() {
                break;
            }
        }
    });

    let mut events = state.events.subscribe();
    let forward_state = state.clone();
    let forward_tx = tx.clone();
    let forwarder = tokio::spawn(async move {
        loop {
            match events.recv().await {
                Ok(message) => {
                    if forward_tx.send(message).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    if let Ok(board) = forward_state.store.board() {
                        let _ = forward_tx.send(ServerMessage::Board { board }).await;
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let event_id = state.store.latest_event_id().unwrap_or(0);
    let _ = tx.send(ServerMessage::Hello { event_id }).await;
    if let Ok(board) = state.store.board() {
        let _ = tx.send(ServerMessage::Board { board }).await;
    }

    while let Some(Ok(message)) = stream.next().await {
        let Message::Text(text) = message else {
            continue;
        };
        let Ok(command) = serde_json::from_str::<ClientCommand>(text.as_str()) else {
            let _ = tx
                .send(ServerMessage::Error {
                    cmd_id: None,
                    message: "invalid websocket command".to_string(),
                })
                .await;
            continue;
        };
        handle_command(&state, command, &tx).await;
    }

    writer.abort();
    forwarder.abort();
}

async fn handle_command(
    state: &AppState,
    command: ClientCommand,
    tx: &mpsc::Sender<ServerMessage>,
) {
    match command {
        ClientCommand::Hello { last_event_id } => {
            let after = last_event_id.unwrap_or(0);
            if let Ok(events) = state.store.events_after(after, 1_000) {
                for event in events {
                    let _ = tx.send(ServerMessage::Event { event }).await;
                }
            }
            if let Ok(board) = state.store.board() {
                let _ = tx.send(ServerMessage::Board { board }).await;
            }
        }
        ClientCommand::Resume { after } => {
            if let Ok(events) = state.store.events_after(after, 1_000) {
                for event in events {
                    let _ = tx.send(ServerMessage::Event { event }).await;
                }
            }
            if let Ok(board) = state.store.board() {
                let _ = tx.send(ServerMessage::Board { board }).await;
            }
        }
        ClientCommand::CreateTicket {
            cmd_id,
            title,
            body,
            acceptance_criteria,
            priority,
            labels,
        } => {
            if title.trim().is_empty() || acceptance_criteria.is_empty() {
                let _ = tx
                    .send(ServerMessage::Error {
                        cmd_id: Some(cmd_id),
                        message: "title and at least one acceptance criterion are required"
                            .to_string(),
                    })
                    .await;
                return;
            }
            match state.store.create_ticket_with(
                title.trim(),
                &body,
                acceptance_criteria,
                priority,
                labels,
            ) {
                Ok(ticket) => {
                    let _ = state.runtime.emit(
                        ticket.id,
                        None,
                        EventKind::TicketCreated,
                        json!({ "title": ticket.title }),
                    );
                    state.runtime.broadcast_board();
                    let _ = state.runtime.start_ticket(ticket.id).await;
                    let _ = tx
                        .send(ServerMessage::Ack {
                            cmd_id,
                            ok: true,
                            message: Some(format!("ticket {}", ticket.id)),
                        })
                        .await;
                }
                Err(error) => {
                    let _ = tx
                        .send(ServerMessage::Error {
                            cmd_id: Some(cmd_id),
                            message: error.to_string(),
                        })
                        .await;
                }
            }
        }
        ClientCommand::EditTicket {
            cmd_id,
            ticket_id,
            title,
            body,
            acceptance_criteria,
            priority,
            labels,
        } => {
            if title.trim().is_empty()
                || acceptance_criteria.is_empty()
                || acceptance_criteria
                    .iter()
                    .any(|criterion| criterion.text.trim().is_empty())
            {
                let _ = tx
                    .send(ServerMessage::Error {
                        cmd_id: Some(cmd_id),
                        message:
                            "title and at least one non-empty acceptance criterion are required"
                                .to_string(),
                    })
                    .await;
                return;
            }
            let before_ticket = match state.store.get_ticket(ticket_id) {
                Ok(Some(ticket)) => ticket,
                Ok(None) => {
                    let _ = tx
                        .send(ServerMessage::Error {
                            cmd_id: Some(cmd_id),
                            message: format!("ticket {ticket_id} does not exist"),
                        })
                        .await;
                    return;
                }
                Err(error) => {
                    let _ = tx
                        .send(ServerMessage::Error {
                            cmd_id: Some(cmd_id),
                            message: error.to_string(),
                        })
                        .await;
                    return;
                }
            };
            match state.store.update_ticket(
                ticket_id,
                title.trim(),
                &body,
                acceptance_criteria,
                priority,
                labels,
            ) {
                Ok(ticket) => {
                    let mut changed = Vec::new();
                    if before_ticket.title != ticket.title {
                        changed.push("title");
                    }
                    if before_ticket.body != ticket.body {
                        changed.push("description");
                    }
                    if before_ticket.acceptance_criteria != ticket.acceptance_criteria {
                        changed.push("acceptance_criteria");
                    }
                    if before_ticket.priority != ticket.priority {
                        changed.push("priority");
                    }
                    if before_ticket.labels != ticket.labels {
                        changed.push("labels");
                    }
                    let before = serde_json::to_value(&before_ticket).unwrap_or_else(|_| json!({}));
                    let after = serde_json::to_value(&ticket).unwrap_or_else(|_| json!({}));
                    let _ = state.store.record_human_interaction(
                        ticket_id,
                        "ticket_edited",
                        Some("ticket"),
                        &before,
                        &after,
                    );
                    let _ = state.runtime.emit(
                        ticket_id,
                        None,
                        EventKind::TicketEdited,
                        json!({ "changed": changed }),
                    );
                    state.runtime.broadcast_board();
                    state.runtime.broadcast_ticket(ticket_id);
                    let _ = tx
                        .send(ServerMessage::Ack {
                            cmd_id,
                            ok: true,
                            message: Some(format!("ticket {ticket_id} updated")),
                        })
                        .await;
                }
                Err(error) => {
                    let _ = tx
                        .send(ServerMessage::Error {
                            cmd_id: Some(cmd_id),
                            message: error.to_string(),
                        })
                        .await;
                }
            }
        }
        ClientCommand::StopTicket {
            cmd_id,
            ticket_id,
            reason,
        } => {
            let result = state.runtime.stop_ticket(ticket_id, reason.as_deref());
            let _ = tx
                .send(ServerMessage::Ack {
                    cmd_id,
                    ok: result.is_ok(),
                    message: result.err().map(|error| error.to_string()),
                })
                .await;
        }
        ClientCommand::ReopenTicket { cmd_id, ticket_id } => {
            let result = state.runtime.reopen_ticket(ticket_id).await;
            let _ = tx
                .send(ServerMessage::Ack {
                    cmd_id,
                    ok: result.is_ok(),
                    message: result.err().map(|error| error.to_string()),
                })
                .await;
        }
        ClientCommand::AnswerQuestion {
            cmd_id,
            ticket_id,
            question_id,
            answer,
        } => {
            let result = state
                .runtime
                .answer_question(ticket_id, question_id, answer);
            let _ = tx
                .send(ServerMessage::Ack {
                    cmd_id,
                    ok: result.is_ok(),
                    message: result.err().map(|error| error.to_string()),
                })
                .await;
        }
        ClientCommand::Comment {
            cmd_id,
            ticket_id,
            text,
        } => {
            let _ = state.store.record_human_interaction(
                ticket_id,
                "comment",
                Some("comment"),
                &json!({}),
                &json!({ "text": text.clone() }),
            );
            let result = state.runtime.emit(
                ticket_id,
                None,
                EventKind::Comment,
                json!({ "text": text, "agent_id": null }),
            );
            state.runtime.broadcast_ticket(ticket_id);
            let _ = tx
                .send(ServerMessage::Ack {
                    cmd_id,
                    ok: result.is_ok(),
                    message: result.err().map(|error| error.to_string()),
                })
                .await;
        }
        ClientCommand::ApproveHarnessChange {
            cmd_id,
            ticket_id,
            proposal_id,
        } => {
            let result = state
                .store
                .set_harness_status(proposal_id, ProposalStatus::Approved)
                .and_then(|_| {
                    state.runtime.emit(
                        ticket_id,
                        None,
                        EventKind::HarnessChangeApplied,
                        json!({ "proposal_id": proposal_id, "status": "approved" }),
                    )
                });
            state.runtime.broadcast_ticket(ticket_id);
            let _ = tx
                .send(ServerMessage::Ack {
                    cmd_id,
                    ok: result.is_ok(),
                    message: result.err().map(|error| error.to_string()),
                })
                .await;
        }
        ClientCommand::AddFollowup {
            cmd_id,
            ticket_id,
            proposal_id,
        } => {
            let result = add_followup(state, ticket_id, proposal_id).await;
            let _ = tx
                .send(ServerMessage::Ack {
                    cmd_id,
                    ok: result.is_ok(),
                    message: result.err().map(|error| error.to_string()),
                })
                .await;
        }
        ClientCommand::SubscribeTicket { ticket_id } => {
            if let Ok(Some(view)) = state.store.ticket_view(ticket_id, 500) {
                let _ = tx.send(ServerMessage::Ticket { ticket: view }).await;
            }
        }
        ClientCommand::Ping => {
            let _ = tx.send(ServerMessage::Pong).await;
        }
    }
}

async fn add_followup(state: &AppState, ticket_id: i64, proposal_id: i64) -> Result<()> {
    let proposal = state
        .store
        .get_followup(proposal_id)?
        .ok_or_else(|| anyhow::anyhow!("followup proposal {proposal_id} does not exist"))?;
    if proposal.ticket_id != ticket_id {
        anyhow::bail!("followup proposal belongs to another ticket");
    }
    let ticket = state.store.create_ticket(
        &proposal.title,
        &proposal.body,
        proposal.acceptance_criteria.clone(),
    )?;
    state
        .store
        .set_followup_status(proposal_id, ProposalStatus::Applied)?;
    let _ = state.runtime.emit(
        ticket_id,
        None,
        EventKind::FollowupAdded,
        json!({ "proposal_id": proposal_id, "new_ticket_id": ticket.id }),
    );
    let _ = state.runtime.emit(
        ticket.id,
        None,
        EventKind::TicketCreated,
        json!({ "title": ticket.title, "from_followup": proposal_id }),
    );
    state.runtime.broadcast_board();
    let _ = state.runtime.start_ticket(ticket.id).await;
    Ok(())
}

async fn static_handler(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    if let Some(file) = Assets::get(path) {
        let mime = mime_guess::from_path(path).first_or_octet_stream();
        return (
            [(header::CONTENT_TYPE, mime.as_ref().to_string())],
            Bytes::from(file.data.into_owned()),
        )
            .into_response();
    }
    match Assets::get("index.html") {
        Some(file) => (
            [(header::CONTENT_TYPE, "text/html".to_string())],
            Bytes::from(file.data.into_owned()),
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

fn internal(error: anyhow::Error) -> Response {
    tracing::error!(%error, "request failed");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(ErrorBody {
            error: error.to_string(),
        }),
    )
        .into_response()
}

fn bad_request(message: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(ErrorBody {
            error: message.to_string(),
        }),
    )
        .into_response()
}
