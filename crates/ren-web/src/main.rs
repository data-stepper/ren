use std::cell::RefCell;
use std::collections::HashMap;

use futures::channel::mpsc;
use futures::{SinkExt, StreamExt};
use gloo_net::http::Request;
use gloo_net::websocket::{futures::WebSocket, Message};
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use leptos::task::spawn_local;
use ren_types::{
    AcceptanceCriterion, AgentRole, AgentRun, AgentStatus, BoardView, ClientCommand, EventKind,
    FollowupProposal, HarnessChangeProposal, Priority, ProposalStatus, ServerMessage, Ticket,
    TicketEvent, TicketPhase, TicketQuestion, TicketStatus, TicketView,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

const COLUMN_ORDER: [TicketStatus; 5] = [
    TicketStatus::Inbox,
    TicketStatus::Working,
    TicketStatus::Review,
    TicketStatus::Blocked,
    TicketStatus::Done,
];

thread_local! {
    static WS_TX: RefCell<Option<mpsc::UnboundedSender<String>>> = const { RefCell::new(None) };
    static CMD_SEQ: RefCell<u64> = const { RefCell::new(0) };
    static ACTIVITY_SEQ: RefCell<u64> = const { RefCell::new(0) };
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConnState {
    Connecting,
    Connected,
    Disconnected,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToastKind {
    Info,
    Ok,
    Err,
}

impl ToastKind {
    fn class(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Ok => "ok",
            Self::Err => "err",
        }
    }
}

#[derive(Clone, PartialEq)]
struct Toast {
    kind: ToastKind,
    text: String,
}

#[derive(Clone, PartialEq)]
struct ActivityLine {
    id: u64,
    ticket_id: i64,
    agent_id: i64,
    text: String,
}

#[derive(Clone, Copy)]
struct AppState {
    tickets: RwSignal<Vec<Ticket>>,
    conn: RwSignal<ConnState>,
    selected: RwSignal<Option<i64>>,
    detail: RwSignal<Option<TicketView>>,
    detail_loading: RwSignal<bool>,
    show_new: RwSignal<bool>,
    last_event_id: RwSignal<Option<i64>>,
    board_event_id: RwSignal<i64>,
    toast: RwSignal<Option<Toast>>,
    agent_counts: RwSignal<HashMap<i64, usize>>,
    activity: RwSignal<Vec<ActivityLine>>,
    pending_create: RwSignal<Option<String>>,
    board_gen: RwSignal<u64>,
    detail_gen: RwSignal<u64>,
}

#[derive(Clone, Copy)]
struct AcRow {
    key: u64,
    text: RwSignal<String>,
}

impl AcRow {
    fn new(key: u64) -> Self {
        Self {
            key,
            text: RwSignal::new(String::new()),
        }
    }

    fn with_text(key: u64, text: impl Into<String>) -> Self {
        Self {
            key,
            text: RwSignal::new(text.into()),
        }
    }
}

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(App);
}

#[component]
fn App() -> impl IntoView {
    let state = AppState {
        tickets: RwSignal::new(Vec::new()),
        conn: RwSignal::new(ConnState::Connecting),
        selected: RwSignal::new(None),
        detail: RwSignal::new(None),
        detail_loading: RwSignal::new(false),
        show_new: RwSignal::new(false),
        last_event_id: RwSignal::new(None),
        board_event_id: RwSignal::new(0),
        toast: RwSignal::new(None),
        agent_counts: RwSignal::new(HashMap::new()),
        activity: RwSignal::new(Vec::new()),
        pending_create: RwSignal::new(None),
        board_gen: RwSignal::new(0),
        detail_gen: RwSignal::new(0),
    };

    provide_context(state);
    spawn_local(load_initial(state));

    view! {
        <div class="app">
            <TopBar/>
            <Board/>
            <Show when=move || state.show_new.get()>
                <NewTicketModal/>
            </Show>
            <Show when=move || state.selected.get().is_some()>
                <DetailDrawer/>
            </Show>
            <ToastView/>
        </div>
    }
}

async fn load_initial(state: AppState) {
    match fetch_board().await {
        Ok(board) => apply_board(state, board),
        Err(err) => toast(
            state,
            ToastKind::Err,
            format!("Failed to load board: {err}"),
        ),
    }
    connect_loop(state).await;
}

async fn connect_loop(state: AppState) {
    let url = ws_url();
    loop {
        state.conn.set(ConnState::Connecting);
        match WebSocket::open(&url) {
            Ok(ws) => {
                let (write, mut read) = ws.split();
                let (tx, rx) = mpsc::unbounded::<String>();
                WS_TX.with(|slot| *slot.borrow_mut() = Some(tx));
                spawn_local(write_loop(write, rx));
                send_ws(&ClientCommand::Hello {
                    last_event_id: state.last_event_id.get_untracked(),
                });
                while let Some(message) = read.next().await {
                    match message {
                        Ok(Message::Text(text)) => {
                            match serde_json::from_str::<ServerMessage>(&text) {
                                Ok(message) => handle_message(state, message),
                                Err(err) => toast(
                                    state,
                                    ToastKind::Err,
                                    format!("Unreadable server message: {err}"),
                                ),
                            }
                        }
                        Ok(Message::Bytes(_)) => {}
                        Err(err) => {
                            if state.conn.get_untracked() == ConnState::Connected {
                                toast(state, ToastKind::Err, format!("WebSocket error: {err}"));
                            }
                            break;
                        }
                    }
                }
            }
            Err(err) => {
                toast(
                    state,
                    ToastKind::Err,
                    format!("WebSocket connection failed: {err}"),
                );
            }
        }

        WS_TX.with(|slot| *slot.borrow_mut() = None);
        let had_pending = state.pending_create.get_untracked().is_some();
        state.pending_create.set(None);
        if had_pending {
            toast(
                state,
                ToastKind::Err,
                "Connection lost before the server acknowledged the request.".to_string(),
            );
        }
        if state.conn.get_untracked() == ConnState::Connected {
            toast(
                state,
                ToastKind::Info,
                "Disconnected. Reconnecting…".to_string(),
            );
        }
        state.conn.set(ConnState::Disconnected);
        TimeoutFuture::new(1500).await;
    }
}

async fn write_loop(
    mut write: futures::stream::SplitSink<WebSocket, Message>,
    mut rx: mpsc::UnboundedReceiver<String>,
) {
    while let Some(text) = rx.next().await {
        if write.send(Message::Text(text)).await.is_err() {
            break;
        }
    }
}

fn handle_message(state: AppState, message: ServerMessage) {
    match message {
        ServerMessage::Hello { event_id } => {
            state.last_event_id.update(|value| {
                *value = Some(value.map_or(event_id, |old| old.max(event_id)));
            });
            state.conn.set(ConnState::Connected);
            if state.board_event_id.get_untracked() == 0 || state.tickets.get_untracked().is_empty()
            {
                schedule_board_refresh(state);
            }
            if let Some(ticket_id) = state.selected.get_untracked() {
                send_ws(&ClientCommand::SubscribeTicket { ticket_id });
                schedule_detail_refresh(state, ticket_id);
            }
        }
        ServerMessage::Board { board } => {
            state.conn.set(ConnState::Connected);
            apply_board(state, board);
        }
        ServerMessage::Ticket { ticket } => {
            state.conn.set(ConnState::Connected);
            let id = ticket.ticket.id;
            state.agent_counts.update(|counts| {
                counts.insert(id, ticket.agents.len());
            });
            let next_ticket = ticket.ticket.clone();
            state.tickets.update(|tickets| {
                if let Some(existing) = tickets.iter_mut().find(|t| t.id == id) {
                    *existing = next_ticket;
                } else {
                    tickets.push(next_ticket);
                }
                sort_tickets(tickets);
            });
            if state.selected.get_untracked() == Some(id) {
                state.detail.set(Some(ticket));
                state.detail_loading.set(false);
            }
        }
        ServerMessage::Event { event } => {
            state.conn.set(ConnState::Connected);
            let ticket_id = event.ticket_id;
            let event_id = event.id;
            let created_at = event.created_at;
            state.last_event_id.update(|value| {
                *value = Some(value.map_or(event_id, |old| old.max(event_id)));
            });
            state.tickets.update(|tickets| {
                if let Some(ticket) = tickets.iter_mut().find(|t| t.id == ticket_id) {
                    if created_at > ticket.updated_at {
                        ticket.updated_at = created_at;
                    }
                }
            });
            if state.selected.get_untracked() == Some(ticket_id) {
                schedule_detail_refresh(state, ticket_id);
            }
            schedule_board_refresh(state);
        }
        ServerMessage::Delta {
            ticket_id,
            agent_id,
            text,
        } => {
            let id = ACTIVITY_SEQ.with(|seq| {
                let mut seq = seq.borrow_mut();
                *seq += 1;
                *seq
            });
            state.activity.update(|lines| {
                lines.push(ActivityLine {
                    id,
                    ticket_id,
                    agent_id,
                    text,
                });
                if lines.len() > 180 {
                    let excess = lines.len() - 180;
                    lines.drain(0..excess);
                }
            });
        }
        ServerMessage::DeltaReset {
            ticket_id,
            agent_id,
        } => {
            state.activity.update(|lines| {
                lines.retain(|line| line.ticket_id != ticket_id || line.agent_id != agent_id);
            });
        }
        ServerMessage::Ack {
            cmd_id,
            ok,
            message,
        } => {
            let is_create =
                state.pending_create.get_untracked().as_deref() == Some(cmd_id.as_str());
            if is_create {
                state.pending_create.set(None);
                if ok {
                    state.show_new.set(false);
                    toast(
                        state,
                        ToastKind::Ok,
                        message.unwrap_or_else(|| "Ticket created".to_string()),
                    );
                } else {
                    toast(
                        state,
                        ToastKind::Err,
                        message.unwrap_or_else(|| "Could not create ticket".to_string()),
                    );
                }
            } else if !ok {
                toast(
                    state,
                    ToastKind::Err,
                    message.unwrap_or_else(|| "Command failed".to_string()),
                );
            } else if let Some(message) = message {
                toast(state, ToastKind::Ok, message);
            }
            if ok {
                schedule_board_refresh(state);
                if let Some(ticket_id) = state.selected.get_untracked() {
                    schedule_detail_refresh(state, ticket_id);
                }
            }
        }
        ServerMessage::Error { message, .. } => {
            state.pending_create.set(None);
            toast(state, ToastKind::Err, message);
        }
        ServerMessage::Pong => {}
    }
}

fn apply_board(state: AppState, board: BoardView) {
    let incoming_event = board.event_id;
    let seen = state
        .last_event_id
        .get_untracked()
        .unwrap_or(incoming_event);
    let is_fresh = incoming_event >= seen;

    state.tickets.update(|tickets| {
        if is_fresh {
            *tickets = board.tickets;
        } else {
            for incoming in board.tickets {
                if let Some(existing) = tickets.iter_mut().find(|t| t.id == incoming.id) {
                    if incoming.updated_at >= existing.updated_at {
                        *existing = incoming;
                    }
                } else {
                    tickets.push(incoming);
                }
            }
        }
        sort_tickets(tickets);
    });

    state.board_event_id.set(incoming_event);
    state.last_event_id.update(|value| {
        *value = Some(value.map_or(incoming_event, |old| old.max(incoming_event)));
    });
}

fn sort_tickets(tickets: &mut [Ticket]) {
    tickets.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| b.id.cmp(&a.id))
    });
}

fn schedule_board_refresh(state: AppState) {
    let generation = state.board_gen.get_untracked() + 1;
    state.board_gen.set(generation);
    spawn_local(async move {
        TimeoutFuture::new(250).await;
        if state.board_gen.get_untracked() != generation {
            return;
        }
        if let Ok(board) = fetch_board().await {
            apply_board(state, board);
        }
    });
}

fn schedule_detail_refresh(state: AppState, ticket_id: i64) {
    let generation = state.detail_gen.get_untracked() + 1;
    state.detail_gen.set(generation);
    spawn_local(async move {
        TimeoutFuture::new(180).await;
        if state.detail_gen.get_untracked() != generation {
            return;
        }
        if state.selected.get_untracked() != Some(ticket_id) {
            return;
        }
        match fetch_ticket(ticket_id).await {
            Ok(view) => {
                if state.selected.get_untracked() != Some(ticket_id)
                    || state.detail_gen.get_untracked() != generation
                {
                    return;
                }
                state.agent_counts.update(|counts| {
                    counts.insert(ticket_id, view.agents.len());
                });
                let next_ticket = view.ticket.clone();
                state.tickets.update(|tickets| {
                    if let Some(existing) = tickets.iter_mut().find(|t| t.id == ticket_id) {
                        *existing = next_ticket;
                        sort_tickets(tickets);
                    }
                });
                state.detail.set(Some(view));
                state.detail_loading.set(false);
            }
            Err(_) => {
                if state.selected.get_untracked() == Some(ticket_id) {
                    state.detail_loading.set(false);
                }
            }
        }
    });
}

fn open_ticket(state: AppState, ticket_id: i64) {
    state.selected.set(Some(ticket_id));
    state.detail.set(None);
    state.detail_loading.set(true);
    let generation = state.detail_gen.get_untracked() + 1;
    state.detail_gen.set(generation);
    send_ws(&ClientCommand::SubscribeTicket { ticket_id });
    spawn_local(async move {
        match fetch_ticket(ticket_id).await {
            Ok(view) => {
                if state.selected.get_untracked() != Some(ticket_id)
                    || state.detail_gen.get_untracked() != generation
                {
                    return;
                }
                state.agent_counts.update(|counts| {
                    counts.insert(ticket_id, view.agents.len());
                });
                let next_ticket = view.ticket.clone();
                state.tickets.update(|tickets| {
                    if let Some(existing) = tickets.iter_mut().find(|t| t.id == ticket_id) {
                        *existing = next_ticket;
                        sort_tickets(tickets);
                    }
                });
                state.detail.set(Some(view));
                state.detail_loading.set(false);
            }
            Err(err) => {
                toast(
                    state,
                    ToastKind::Err,
                    format!("Failed to load ticket #{ticket_id}: {err}"),
                );
                if state.selected.get_untracked() == Some(ticket_id) {
                    state.detail_loading.set(false);
                }
            }
        }
    });
}

fn close_ticket(state: AppState) {
    state.selected.set(None);
    state.detail.set(None);
    state.detail_loading.set(false);
}

async fn fetch_board() -> Result<BoardView, String> {
    api_get("/api/board").await
}

async fn fetch_ticket(ticket_id: i64) -> Result<TicketView, String> {
    api_get(&format!("/api/tickets/{ticket_id}")).await
}

async fn api_get<T: DeserializeOwned>(path: &str) -> Result<T, String> {
    let response = Request::get(path)
        .send()
        .await
        .map_err(|err| err.to_string())?;
    if !response.ok() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(format!("HTTP {status}: {body}"));
    }
    response.json::<T>().await.map_err(|err| err.to_string())
}

fn send_ws(command: &ClientCommand) -> bool {
    let Ok(text) = serde_json::to_string(command) else {
        return false;
    };
    WS_TX.with(|slot| match slot.borrow().as_ref() {
        Some(tx) => tx.unbounded_send(text).is_ok(),
        None => false,
    })
}

fn cmd_id() -> String {
    CMD_SEQ.with(|seq| {
        let mut seq = seq.borrow_mut();
        *seq += 1;
        format!("c{}-{}", js_sys::Date::now() as u64, *seq)
    })
}

fn ws_url() -> String {
    let Some(window) = web_sys::window() else {
        return "ws://localhost/ws".to_string();
    };
    let location = window.location();
    let scheme = if location.protocol().unwrap_or_default() == "https:" {
        "wss"
    } else {
        "ws"
    };
    let host = location.host().unwrap_or_default();
    format!("{scheme}://{host}/ws")
}

fn toast(state: AppState, kind: ToastKind, text: impl Into<String>) {
    let next = Toast {
        kind,
        text: text.into(),
    };
    state.toast.set(Some(next.clone()));
    spawn_local(async move {
        TimeoutFuture::new(4200).await;
        if state.toast.get_untracked().as_ref() == Some(&next) {
            state.toast.set(None);
        }
    });
}

#[component]
fn TopBar() -> impl IntoView {
    let state = expect_context::<AppState>();
    view! {
        <header class="topbar">
            <div class="brand">
                <span class="brand-seal" lang="zh" aria-label="ren — human">"人"</span>
                <div class="brand-text">
                    <span class="brand-name">"ren"</span>
                    <span class="brand-sub">"ticket board"</span>
                </div>
            </div>
            <div class="top-actions">
                <span class=move || format!("conn {}", conn_class(state.conn.get()))>
                    <span class="conn-dot"></span>
                    {move || conn_label(state.conn.get())}
                </span>
                <button
                    class="primary"
                    on:click=move |_| state.show_new.set(true)
                >
                    <span class="plus">"+"</span>
                    "New ticket"
                </button>
            </div>
        </header>
    }
}

#[component]
fn Board() -> impl IntoView {
    view! {
        <main class="board">
            {COLUMN_ORDER
                .into_iter()
                .map(|status| view! { <BoardColumn status=status/> })
                .collect_view()}
        </main>
    }
}

#[component]
fn BoardColumn(status: TicketStatus) -> impl IntoView {
    let state = expect_context::<AppState>();
    let tickets = move || {
        let mut tickets: Vec<Ticket> = state
            .tickets
            .get()
            .into_iter()
            .filter(|ticket| ticket.status == status)
            .collect();
        tickets.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        tickets
    };
    let count = move || tickets().len();

    view! {
        <section class=move || format!("column col-{}", status.as_str())>
            <header class="column-head">
                <span class=move || format!("status-dot dot-{}", status.as_str())></span>
                <h2>{status_label(status)}</h2>
                <span class="count">{move || count()}</span>
            </header>
            <div class="column-body">
                <Show when=move || count() == 0>
                    <div class="empty">"No tickets"</div>
                </Show>
                <For each=tickets key=|ticket| (ticket.id, ticket.updated_at) let(ticket)>
                    <TicketCard ticket=ticket/>
                </For>
            </div>
        </section>
    }
}

#[component]
fn TicketCard(ticket: Ticket) -> impl IntoView {
    let state = expect_context::<AppState>();
    let id = ticket.id;
    let title = ticket.title.clone();
    let phase = ticket.phase;
    let priority = ticket.priority;
    let updated_at = ticket.updated_at;
    let has_labels = !ticket.labels.is_empty();
    let labels: Vec<String> = ticket.labels.iter().take(2).cloned().collect();
    let extra_labels = ticket.labels.len().saturating_sub(2);
    let agent_count = move || state.agent_counts.get().get(&id).copied().unwrap_or(0);
    let has_agents = move || agent_count() > 0;
    let labels_block = if has_labels {
        view! {
            <div class="card-labels">
                {labels
                    .into_iter()
                    .map(|label| view! { <span class="label-chip">{label}</span> })
                    .collect_view()}
                {if extra_labels > 0 {
                    view! {
                        <span class="label-chip label-more">{format!("+{extra_labels}")}</span>
                    }
                        .into_any()
                } else {
                    ().into_any()
                }}
            </div>
        }
        .into_any()
    } else {
        ().into_any()
    };

    view! {
        <article
            class="card"
            role="button"
            tabindex="0"
            on:click=move |_| open_ticket(state, id)
            on:keydown=move |ev| {
                if ev.key() == "Enter" || ev.key() == " " {
                    ev.prevent_default();
                    open_ticket(state, id);
                }
            }
        >
            <div class="card-title">{title}</div>
            <div class="card-meta">
                <Show when=move || priority != Priority::None>
                    <span class=format!("priority-badge priority-{}", priority.as_str())>
                        {priority_label(priority)}
                    </span>
                </Show>
                <span class=move || format!("phase-badge phase-{}", phase.as_str())>
                    {phase_label(phase)}
                </span>
                <span class="card-time">{relative_time(updated_at)}</span>
                <Show when=has_agents>
                    <span class="card-agents">
                        {move || {
                            let count = agent_count();
                            format!("{count} agent{}", if count == 1 { "" } else { "s" })
                        }}
                    </span>
                </Show>
            </div>
            {labels_block}
        </article>
    }
}

#[component]
fn NewTicketModal() -> impl IntoView {
    let state = expect_context::<AppState>();
    let title = RwSignal::new(String::new());
    let body = RwSignal::new(String::new());
    let rows = RwSignal::new(vec![AcRow::new(1)]);
    let next_key = RwSignal::new(2_u64);
    let form_error = RwSignal::new(Option::<String>::None);
    let priority = RwSignal::new(Priority::None);
    let labels = RwSignal::new(String::new());

    let close = move || {
        if state.pending_create.get_untracked().is_none() {
            state.show_new.set(false);
        }
    };

    let add_row = move || {
        let key = next_key.get_untracked();
        next_key.set(key + 1);
        rows.update(|rows| rows.push(AcRow::new(key)));
    };

    let remove_row = move |key: u64| {
        rows.update(|rows| rows.retain(|row| row.key != key));
    };

    let submit = move || {
        let title_text = title.get_untracked().trim().to_string();
        if title_text.is_empty() {
            form_error.set(Some("Title is required.".to_string()));
            return;
        }

        let mut acceptance_criteria = Vec::new();
        for row in rows.get_untracked() {
            let text = row.text.get_untracked().trim().to_string();
            if text.is_empty() {
                continue;
            }
            acceptance_criteria.push(AcceptanceCriterion {
                id: format!("AC{}", acceptance_criteria.len() + 1),
                text,
                verification: None,
            });
        }

        if acceptance_criteria.is_empty() {
            form_error.set(Some(
                "Add at least one acceptance criterion with text.".to_string(),
            ));
            return;
        }

        form_error.set(None);
        let cmd_id = cmd_id();
        let command = ClientCommand::CreateTicket {
            cmd_id: cmd_id.clone(),
            title: title_text,
            body: body.get_untracked(),
            acceptance_criteria,
            priority: priority.get_untracked(),
            labels: parse_labels(&labels.get_untracked()),
        };

        if state.conn.get_untracked() != ConnState::Connected || !send_ws(&command) {
            form_error.set(Some(
                "Not connected to the server. Reconnecting…".to_string(),
            ));
            return;
        }

        state.pending_create.set(Some(cmd_id));
    };

    view! {
        <div class="modal-backdrop" on:click=move |_| close()>
            <div
                class="modal"
                role="dialog"
                aria-modal="true"
                aria-label="New ticket"
                on:click=|ev| ev.stop_propagation()
            >
                <div class="modal-head">
                    <div>
                        <h2>"New ticket"</h2>
                        <div class="hint">"Describe the work and its acceptance criteria."</div>
                    </div>
                    <button
                        type="button"
                        class="icon-btn"
                        on:click=move |_| close()
                        aria-label="Close"
                    >
                        "×"
                    </button>
                </div>
                <form on:submit=move |ev| {
                    ev.prevent_default();
                    submit();
                }>
                    <div class="modal-body">
                        <div class="field">
                            <div class="field-head">
                                <label>
                                    "Acceptance criteria"
                                    <span class="req">"*"</span>
                                </label>
                            </div>
                            <div class="ac-editor">
                                <For each=move || rows.get() key=|row| row.key let(row)>
                                    <div class="ac-row">
                                        <input
                                            type="text"
                                            class="ac-input"
                                            placeholder="Required, testable statement"
                                            prop:value=move || row.text.get()
                                            on:input=move |ev| row.text.set(event_target_value(&ev))
                                            on:keydown=move |ev| {
                                                if ev.key() == "Enter" {
                                                    ev.prevent_default();
                                                    add_row();
                                                }
                                            }
                                        />
                                        <button
                                            type="button"
                                            class="ac-remove"
                                            on:click=move |_| remove_row(row.key)
                                            aria-label="Remove criterion"
                                        >
                                            "−"
                                        </button>
                                    </div>
                                </For>
                                <button
                                    type="button"
                                    class="ac-add"
                                    on:click=move |_| add_row()
                                >
                                    "+ Add criterion"
                                </button>
                            </div>
                            <div class="hint">
                                "At least one criterion with text is required. Criteria are human-owned."
                            </div>
                        </div>
                        <div class="field">
                            <label for="nt-title">
                                "Title"
                                <span class="req">"*"</span>
                            </label>
                            <input
                                id="nt-title"
                                type="text"
                                placeholder="What needs to happen?"
                                prop:value=move || title.get()
                                on:input=move |ev| title.set(event_target_value(&ev))
                            />
                        </div>
                        <div class="field">
                            <label for="nt-body">"Description"</label>
                            <textarea
                                id="nt-body"
                                rows="4"
                                placeholder="Context, constraints, links…"
                                prop:value=move || body.get()
                                on:input=move |ev| body.set(event_target_value(&ev))
                            ></textarea>
                        </div>
                        <div class="field-grid">
                            <div class="field">
                                <label for="nt-priority">"Priority"</label>
                                <select
                                    id="nt-priority"
                                    prop:value=move || priority.get().as_str()
                                    on:change=move |ev| {
                                        priority.set(
                                            Priority::parse(&event_target_value(&ev))
                                                .unwrap_or(Priority::None),
                                        )
                                    }
                                >
                                    {Priority::ALL
                                        .into_iter()
                                        .map(|value| {
                                            view! {
                                                <option
                                                    value=value.as_str()
                                                    selected=move || priority.get() == value
                                                >
                                                    {priority_label(value)}
                                                </option>
                                            }
                                        })
                                        .collect_view()}
                                </select>
                            </div>
                            <div class="field">
                                <label for="nt-labels">"Labels"</label>
                                <input
                                    id="nt-labels"
                                    type="text"
                                    placeholder="comma, separated"
                                    prop:value=move || labels.get()
                                    on:input=move |ev| labels.set(event_target_value(&ev))
                                />
                            </div>
                        </div>
                        <Show when=move || form_error.get().is_some()>
                            <div class="form-error">
                                {move || form_error.get().unwrap_or_default()}
                            </div>
                        </Show>
                    </div>
                    <div class="modal-foot">
                        <button
                            type="button"
                            class="ghost"
                            on:click=move |_| close()
                            disabled=move || state.pending_create.get().is_some()
                        >
                            "Cancel"
                        </button>
                        <button
                            type="submit"
                            class="primary"
                            disabled=move || state.pending_create.get().is_some()
                        >
                            {move || {
                                if state.pending_create.get().is_some() {
                                    "Creating…"
                                } else {
                                    "Create ticket"
                                }
                            }}
                        </button>
                    </div>
                </form>
            </div>
        </div>
    }
}

#[component]
fn DetailDrawer() -> impl IntoView {
    let state = expect_context::<AppState>();
    view! {
        <div class="drawer-backdrop" on:click=move |_| close_ticket(state)>
            <aside
                class="drawer"
                role="dialog"
                aria-modal="true"
                aria-label="Ticket details"
                on:click=|ev| ev.stop_propagation()
            >
                <button
                    type="button"
                    class="drawer-close icon-btn"
                    on:click=move |_| close_ticket(state)
                    aria-label="Close"
                >
                    "×"
                </button>
                <div class="drawer-scroll">
                    <Show when=move || state.detail.get().is_some()>
                        <DetailContent/>
                    </Show>
                    <Show when=move || {
                        state.detail.get().is_none() && state.detail_loading.get()
                    }>
                        <div class="detail-placeholder">
                            <div class="spinner"></div>
                            <p>"Loading ticket…"</p>
                        </div>
                    </Show>
                    <Show when=move || {
                        state.detail.get().is_none() && !state.detail_loading.get()
                    }>
                        <div class="detail-placeholder">
                            <p>"Could not load this ticket."</p>
                        </div>
                    </Show>
                </div>
            </aside>
        </div>
    }
}

#[component]
fn DetailContent() -> impl IntoView {
    let state = expect_context::<AppState>();

    let title = move || {
        state
            .detail
            .get()
            .map(|view| view.ticket.title)
            .unwrap_or_default()
    };
    let status = move || {
        state
            .detail
            .get()
            .map(|view| view.ticket.status)
            .unwrap_or(TicketStatus::Inbox)
    };
    let phase = move || {
        state
            .detail
            .get()
            .map(|view| view.ticket.phase)
            .unwrap_or(TicketPhase::Idle)
    };
    let body = move || {
        state
            .detail
            .get()
            .map(|view| view.ticket.body)
            .unwrap_or_default()
    };
    let updated_at = move || {
        state
            .detail
            .get()
            .map(|view| view.ticket.updated_at)
            .unwrap_or_default()
    };
    let created_at = move || {
        state
            .detail
            .get()
            .map(|view| view.ticket.created_at)
            .unwrap_or_default()
    };
    let acceptance_criteria = move || {
        state
            .detail
            .get()
            .map(|view| view.ticket.acceptance_criteria)
            .unwrap_or_default()
    };
    let open_questions = move || {
        state
            .detail
            .get()
            .map(|view| {
                view.questions
                    .into_iter()
                    .filter(|question| question.answer.is_none())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    let activity = move || {
        let selected = state.selected.get();
        let mut lines: Vec<ActivityLine> = state
            .activity
            .get()
            .into_iter()
            .filter(|line| Some(line.ticket_id) == selected)
            .collect();
        lines.reverse();
        lines.truncate(60);
        lines
    };

    let priority = move || {
        state
            .detail
            .get()
            .map(|view| view.ticket.priority)
            .unwrap_or(Priority::None)
    };
    let labels = move || {
        state
            .detail
            .get()
            .map(|view| view.ticket.labels)
            .unwrap_or_default()
    };
    let comments = move || {
        let mut comments = state
            .detail
            .get()
            .map(|view| {
                view.events
                    .into_iter()
                    .filter(|event| event.kind == EventKind::Comment)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        comments.reverse();
        comments
    };

    let edit_mode = RwSignal::new(false);
    let draft_title = RwSignal::new(String::new());
    let draft_body = RwSignal::new(String::new());
    let draft_priority = RwSignal::new(Priority::None);
    let draft_labels = RwSignal::new(String::new());
    let draft_rows = RwSignal::new(Vec::<AcRow>::new());
    let draft_next_key = RwSignal::new(1_u64);
    let comment_text = RwSignal::new(String::new());

    let add_draft_row = move || {
        let key = draft_next_key.get_untracked();
        draft_next_key.set(key + 1);
        draft_rows.update(|rows| rows.push(AcRow::new(key)));
    };

    let remove_draft_row = move |key: u64| {
        draft_rows.update(|rows| rows.retain(|row| row.key != key));
    };

    let start_edit = move |_| {
        let Some(view) = state.detail.get_untracked() else {
            return;
        };
        draft_title.set(view.ticket.title.clone());
        draft_body.set(view.ticket.body.clone());
        draft_priority.set(view.ticket.priority);
        draft_labels.set(view.ticket.labels.join(", "));
        let mut key = 0_u64;
        let mut rows = Vec::new();
        for criterion in view.ticket.acceptance_criteria.iter() {
            key += 1;
            rows.push(AcRow::with_text(key, criterion.text.clone()));
        }
        if rows.is_empty() {
            key += 1;
            rows.push(AcRow::new(key));
        }
        draft_rows.set(rows);
        draft_next_key.set(key + 1);
        edit_mode.set(true);
    };

    let cancel_edit = move |_| edit_mode.set(false);

    let save_edit = move |_| {
        let Some(view) = state.detail.get_untracked() else {
            return;
        };
        let ticket_id = view.ticket.id;
        let title_text = draft_title.get_untracked().trim().to_string();
        if title_text.is_empty() {
            toast(state, ToastKind::Err, "Title is required.");
            return;
        }
        let existing_criteria = view.ticket.acceptance_criteria.clone();
        let mut acceptance_criteria = Vec::new();
        for row in draft_rows.get_untracked() {
            let text = row.text.get_untracked().trim().to_string();
            if text.is_empty() {
                continue;
            }
            let index = acceptance_criteria.len();
            acceptance_criteria.push(AcceptanceCriterion {
                id: format!("AC{}", index + 1),
                text,
                verification: existing_criteria
                    .get(index)
                    .and_then(|criterion| criterion.verification.clone()),
            });
        }
        if acceptance_criteria.is_empty() {
            toast(
                state,
                ToastKind::Err,
                "Add at least one acceptance criterion with text.",
            );
            return;
        }
        let command = ClientCommand::EditTicket {
            cmd_id: cmd_id(),
            ticket_id,
            title: title_text,
            body: draft_body.get_untracked(),
            acceptance_criteria,
            priority: draft_priority.get_untracked(),
            labels: parse_labels(&draft_labels.get_untracked()),
        };
        if send_ws(&command) {
            edit_mode.set(false);
            toast(state, ToastKind::Info, "Saving ticket…");
        } else {
            toast(state, ToastKind::Err, "Not connected");
        }
    };

    let submit_comment = move || {
        let text = comment_text.get_untracked().trim().to_string();
        if text.is_empty() {
            return;
        }
        let Some(view) = state.detail.get_untracked() else {
            return;
        };
        let command = ClientCommand::Comment {
            cmd_id: cmd_id(),
            ticket_id: view.ticket.id,
            text,
        };
        if send_ws(&command) {
            comment_text.set(String::new());
        } else {
            toast(state, ToastKind::Err, "Not connected");
        }
    };

    let stop = move |_| {
        let Some(view) = state.detail.get_untracked() else {
            return;
        };
        let ticket_id = view.ticket.id;
        let reason = match web_sys::window() {
            Some(window) => match window.prompt_with_message("Reason for stopping (optional):") {
                Ok(Some(reason)) => {
                    let reason = reason.trim().to_string();
                    if reason.is_empty() {
                        None
                    } else {
                        Some(reason)
                    }
                }
                Ok(None) => return,
                Err(_) => None,
            },
            None => None,
        };
        let command = ClientCommand::StopTicket {
            cmd_id: cmd_id(),
            ticket_id,
            reason,
        };
        if send_ws(&command) {
            toast(state, ToastKind::Info, "Stop requested".to_string());
        } else {
            toast(state, ToastKind::Err, "Not connected".to_string());
        }
    };

    let reopen = move |_| {
        let Some(view) = state.detail.get_untracked() else {
            return;
        };
        let ticket_id = view.ticket.id;
        let command = ClientCommand::ReopenTicket {
            cmd_id: cmd_id(),
            ticket_id,
        };
        if send_ws(&command) {
            toast(state, ToastKind::Info, "Reopen requested".to_string());
        } else {
            toast(state, ToastKind::Err, "Not connected".to_string());
        }
    };

    view! {
        <header class="detail-head">
            <div class="detail-title">{move || title()}</div>
            <div class="detail-badges">
                <span class=move || {
                    format!("status-badge status-{}", status().as_str())
                }>
                    {move || status_label(status())}
                </span>
                <span class=move || {
                    format!("phase-badge phase-{}", phase().as_str())
                }>
                    {move || phase_label(phase())}
                </span>
                <Show when=move || priority() != Priority::None>
                    <span class=move || {
                        format!("priority-badge priority-{}", priority().as_str())
                    }>
                        {move || priority_label(priority())}
                    </span>
                </Show>
                <span class="ticket-id">
                    {move || format!("#{}", state.selected.get().unwrap_or(0))}
                </span>
            </div>
            <Show when=move || !labels().is_empty()>
                <div class="detail-labels">
                    {move || {
                        labels()
                            .into_iter()
                            .map(|label| view! { <span class="label-chip">{label}</span> })
                            .collect_view()
                    }}
                </div>
            </Show>
            <div class="detail-meta">
                <span>{move || format!("Updated {}", relative_time(updated_at()))}</span>
                <span>{move || format!("Created {}", relative_time(created_at()))}</span>
            </div>
            <div class="detail-actions">
                <button
                    type="button"
                    on:click=move |ev| start_edit(ev)
                    disabled=move || edit_mode.get()
                >
                    "Edit"
                </button>
                <button
                    type="button"
                    class="danger"
                    on:click=move |ev| stop(ev)
                    disabled=move || status() == TicketStatus::Done
                >
                    "Stop"
                </button>
                <button
                    type="button"
                    on:click=move |ev| reopen(ev)
                    disabled=move || {
                        !matches!(status(), TicketStatus::Done | TicketStatus::Blocked)
                    }
                >
                    "Reopen"
                </button>
            </div>
        </header>

        <Show when=move || !edit_mode.get()>
            <section class="detail-ac">
                <div class="section-head">
                    <h3>"Acceptance criteria"</h3>
                    <span class="human-badge">"human-owned"</span>
                </div>
                <p class="note">
                    "Read-only here. These criteria are owned and edited by humans."
                </p>
                <Show when=move || acceptance_criteria().is_empty()>
                    <div class="empty small-empty">"No acceptance criteria."</div>
                </Show>
                <ul class="ac-list">
                    {move || {
                        acceptance_criteria()
                            .into_iter()
                            .map(|criterion| {
                                view! {
                                    <li class="ac-item">
                                        <div class="ac-id">{criterion.id}</div>
                                        <div class="ac-text">{criterion.text}</div>
                                        {match criterion.verification {
                                            Some(verification) => view! {
                                                <div class="ac-verify">
                                                    <span class="verify-label">"verify"</span>
                                                    {verification}
                                                </div>
                                            }
                                                .into_any(),
                                            None => ().into_any(),
                                        }}
                                    </li>
                                }
                            })
                            .collect_view()
                    }}
                </ul>
            </section>

            <section class="detail-context">
                <div class="section-head">
                    <h3>"Description"</h3>
                </div>
                <Show when=move || body().trim().is_empty()>
                    <p class="note">"No description provided."</p>
                </Show>
                <p class="description">{move || body()}</p>
            </section>
        </Show>

        <Show when=move || edit_mode.get()>
            <section class="detail-edit">
                <div class="section-head">
                    <h3>"Edit ticket"</h3>
                </div>
                <div class="field">
                    <label for="et-title">
                        "Title"
                        <span class="req">"*"</span>
                    </label>
                    <input
                        id="et-title"
                        type="text"
                        placeholder="What needs to happen?"
                        prop:value=move || draft_title.get()
                        on:input=move |ev| draft_title.set(event_target_value(&ev))
                    />
                </div>
                <div class="field">
                    <label for="et-body">"Description"</label>
                    <textarea
                        id="et-body"
                        rows="4"
                        placeholder="Context, constraints, links…"
                        prop:value=move || draft_body.get()
                        on:input=move |ev| draft_body.set(event_target_value(&ev))
                    ></textarea>
                </div>
                <div class="field-grid">
                    <div class="field">
                        <label for="et-priority">"Priority"</label>
                        <select
                            id="et-priority"
                            prop:value=move || draft_priority.get().as_str()
                            on:change=move |ev| {
                                draft_priority.set(
                                    Priority::parse(&event_target_value(&ev))
                                        .unwrap_or(Priority::None),
                                )
                            }
                        >
                            {Priority::ALL
                                .into_iter()
                                .map(|value| {
                                    view! {
                                        <option
                                            value=value.as_str()
                                            selected=move || draft_priority.get() == value
                                        >
                                            {priority_label(value)}
                                        </option>
                                    }
                                })
                                .collect_view()}
                        </select>
                    </div>
                    <div class="field">
                        <label for="et-labels">"Labels"</label>
                        <input
                            id="et-labels"
                            type="text"
                            placeholder="comma, separated"
                            prop:value=move || draft_labels.get()
                            on:input=move |ev| draft_labels.set(event_target_value(&ev))
                        />
                    </div>
                </div>
                <div class="field">
                    <div class="field-head">
                        <label>
                            "Acceptance criteria"
                            <span class="req">"*"</span>
                        </label>
                    </div>
                    <div class="ac-editor">
                        <For each=move || draft_rows.get() key=|row| row.key let(row)>
                            <div class="ac-row">
                                <input
                                    type="text"
                                    class="ac-input"
                                    placeholder="Required, testable statement"
                                    prop:value=move || row.text.get()
                                    on:input=move |ev| row.text.set(event_target_value(&ev))
                                    on:keydown=move |ev| {
                                        if ev.key() == "Enter" {
                                            ev.prevent_default();
                                            add_draft_row();
                                        }
                                    }
                                />
                                <button
                                    type="button"
                                    class="ac-remove"
                                    on:click=move |_| remove_draft_row(row.key)
                                    aria-label="Remove criterion"
                                >
                                    "×"
                                </button>
                            </div>
                        </For>
                        <button
                            type="button"
                            class="ac-add"
                            on:click=move |_| add_draft_row()
                        >
                            "+ Add criterion"
                        </button>
                    </div>
                </div>
                <div class="edit-actions">
                    <button
                        type="button"
                        class="ghost"
                        on:click=move |ev| cancel_edit(ev)
                    >
                        "Cancel"
                    </button>
                    <button
                        type="button"
                        class="primary"
                        on:click=move |ev| save_edit(ev)
                    >
                        "Save"
                    </button>
                </div>
            </section>
        </Show>

        <section class="detail-section">
            <div class="section-head">
                <h3>"Comments"</h3>
                <span class="count">{move || comments().len()}</span>
            </div>
            <div class="comment-composer">
                <textarea
                    rows="2"
                    placeholder="Leave a comment…"
                    prop:value=move || comment_text.get()
                    on:input=move |ev| comment_text.set(event_target_value(&ev))
                    on:keydown=move |ev| {
                        if ev.key() == "Enter" && (ev.meta_key() || ev.ctrl_key()) {
                            ev.prevent_default();
                            submit_comment();
                        }
                    }
                ></textarea>
                <button
                    type="button"
                    class="primary small"
                    disabled=move || comment_text.get().trim().is_empty()
                    on:click=move |_| submit_comment()
                >
                    "Comment"
                </button>
            </div>
            <Show when=move || comments().is_empty()>
                <p class="note quiet">"No comments yet."</p>
            </Show>
            <div class="comment-thread">
                <For each=comments key=|event| event.id let(event)>
                    <CommentRow event=event/>
                </For>
            </div>
        </section>

        <section class="detail-section">
            <div class="section-head">
                <h3>"Live activity"</h3>
                <span class="live-dot"></span>
            </div>
            <div class="activity-log">
                <Show when=move || activity().is_empty()>
                    <div class="activity-empty">"Waiting for agent output…"</div>
                </Show>
                <For each=activity key=|line| line.id let(line)>
                    <div class="activity-line">
                        <span class="who">
                            {format!("agent {}", line.agent_id)}
                        </span>
                        <span class="what">{line.text}</span>
                    </div>
                </For>
            </div>
        </section>

        <section class="detail-section">
            <div class="section-head">
                <h3>"Questions"</h3>
            </div>
            <Show when=move || open_questions().is_empty()>
                <p class="note">"No open questions."</p>
            </Show>
            <For each=open_questions key=|question| question.id let(question)>
                <QuestionView question=question/>
            </For>
        </section>

        <section class="detail-section">
            <div class="section-head">
                <h3>"Agents"</h3>
                <span class="count">
                    {move || state.detail.get().map(|view| view.agents.len()).unwrap_or(0)}
                </span>
            </div>
            <Show when=move || {
                state.detail.get().map(|view| view.agents.is_empty()).unwrap_or(true)
            }>
                <p class="note">"No agents have run on this ticket yet."</p>
            </Show>
            <div class="agent-list">
                <For
                    each=move || state.detail.get().map(|view| view.agents).unwrap_or_default()
                    key=|agent| (agent.id, agent.updated_at)
                    let(agent)
                >
                    <AgentCard agent=agent/>
                </For>
            </div>
        </section>

        <section class="detail-section">
            <div class="section-head">
                <h3>"Events"</h3>
                <span class="count">
                    {move || state.detail.get().map(|view| view.events.len()).unwrap_or(0)}
                </span>
            </div>
            <Show when=move || {
                state.detail.get().map(|view| view.events.is_empty()).unwrap_or(true)
            }>
                <p class="note">"No events yet."</p>
            </Show>
            <div class="event-list">
                <For
                    each=move || {
                        let mut events = state
                            .detail
                            .get()
                            .map(|view| view.events)
                            .unwrap_or_default();
                        events.reverse();
                        events
                    }
                    key=|event| event.id
                    let(event)
                >
                    <EventRow event=event/>
                </For>
            </div>
        </section>

        <section class="detail-section">
            <div class="section-head">
                <h3>"Followups"</h3>
            </div>
            <Show when=move || {
                state
                    .detail
                    .get()
                    .map(|view| view.followups.is_empty())
                    .unwrap_or(true)
            }>
                <p class="note">"No followup proposals."</p>
            </Show>
            <div class="proposal-list">
                <For
                    each=move || {
                        state.detail.get().map(|view| view.followups).unwrap_or_default()
                    }
                    key=|proposal| (proposal.id, proposal.status.as_str())
                    let(proposal)
                >
                    <FollowupRow proposal=proposal/>
                </For>
            </div>
        </section>

        <section class="detail-section">
            <div class="section-head">
                <h3>"Harness changes"</h3>
            </div>
            <Show when=move || {
                state
                    .detail
                    .get()
                    .map(|view| view.harness_changes.is_empty())
                    .unwrap_or(true)
            }>
                <p class="note">"No harness change proposals."</p>
            </Show>
            <div class="proposal-list">
                <For
                    each=move || {
                        state
                            .detail
                            .get()
                            .map(|view| view.harness_changes)
                            .unwrap_or_default()
                    }
                    key=|proposal| (proposal.id, proposal.status.as_str())
                    let(proposal)
                >
                    <HarnessRow proposal=proposal/>
                </For>
            </div>
        </section>
    }
}

#[component]
fn CommentRow(event: TicketEvent) -> impl IntoView {
    let text = event_summary(&event).unwrap_or_else(|| "(comment)".to_string());
    let author = event
        .agent_id
        .map(|id| format!("agent {id}"))
        .unwrap_or_else(|| "human".to_string());
    let time = relative_time(event.created_at);

    view! {
        <div class="comment">
            <div class="comment-head">
                <span class="comment-author">{author}</span>
                <span class="comment-time">{time}</span>
            </div>
            <div class="comment-body">{text}</div>
        </div>
    }
}

#[component]
fn QuestionView(question: TicketQuestion) -> impl IntoView {
    let state = expect_context::<AppState>();
    let answer = RwSignal::new(String::new());
    let sent = RwSignal::new(false);
    let ticket_id = question.ticket_id;
    let question_id = question.id;
    let question_text = question.question.clone();
    let options = question.options.clone();

    let submit = move |answer: String| {
        let answer = answer.trim().to_string();
        if answer.is_empty() {
            return;
        }
        let command = ClientCommand::AnswerQuestion {
            cmd_id: cmd_id(),
            ticket_id,
            question_id,
            answer,
        };
        if send_ws(&command) {
            sent.set(true);
            toast(state, ToastKind::Info, "Answer sent".to_string());
        } else {
            toast(state, ToastKind::Err, "Not connected".to_string());
        }
    };

    view! {
        <div class="question">
            <div class="question-text">{question_text}</div>
            <div class="question-options">
                {options
                    .into_iter()
                    .map(|option| {
                        let value = option.clone();
                        view! {
                            <button
                                type="button"
                                class="option"
                                disabled=move || sent.get()
                                on:click=move |_| submit(value.clone())
                            >
                                {option}
                            </button>
                        }
                    })
                    .collect_view()}
            </div>
            <div class="answer-row">
                <input
                    type="text"
                    placeholder="Or type an answer…"
                    prop:value=move || answer.get()
                    on:input=move |ev| answer.set(event_target_value(&ev))
                    on:keydown=move |ev| {
                        if ev.key() == "Enter" {
                            ev.prevent_default();
                            submit(answer.get_untracked());
                        }
                    }
                    disabled=move || sent.get()
                />
                <button
                    type="button"
                    class="primary"
                    disabled=move || sent.get()
                    on:click=move |_| submit(answer.get_untracked())
                >
                    "Send"
                </button>
            </div>
            <Show when=move || sent.get()>
                <div class="note ok">"Answer sent."</div>
            </Show>
        </div>
    }
}

#[component]
fn AgentCard(agent: AgentRun) -> impl IntoView {
    let role = agent_role_label(agent.role);
    let status = agent_status_label(agent.status);
    let status_class = format!("agent-status status-{}", agent.status.as_str());
    let id = agent.id;
    let model = agent.model.clone();
    let started = relative_time(agent.started_at);
    let ended = agent.ended_at.map(relative_time);
    let task = truncate(&agent.task, 320);
    let tools = agent.tools.clone();
    let report = agent.report.as_ref().map(pretty_json);

    view! {
        <div class="agent-card">
            <div class="agent-head">
                <span class="agent-role">{role}</span>
                <span class=status_class>{status}</span>
                <span class="agent-id">{format!("#{id}")}</span>
            </div>
            <div class="agent-meta">
                <span>{model}</span>
                <span>{format!("started {started}")}</span>
                <span>{ended.map(|value| format!("ended {value}")).unwrap_or_default()}</span>
            </div>
            <div class="agent-task">{task}</div>
            <div class="chips">
                {tools
                    .into_iter()
                    .map(|tool| view! { <span class="chip">{tool}</span> })
                    .collect_view()}
            </div>
            {match report {
                Some(report) => {
                    view! {
                        <details class="report">
                            <summary>{truncate(&report, 110).replace('\n', " ")}</summary>
                            <pre>{report}</pre>
                        </details>
                    }
                        .into_any()
                }
                None => view! { <div class="note">"No report yet."</div> }.into_any(),
            }}
        </div>
    }
}

#[component]
fn EventRow(event: TicketEvent) -> impl IntoView {
    let summary = event_summary(&event);
    let kind = event_kind_label(event.kind);
    let agent = event.agent_id;
    let time = relative_time(event.created_at);
    let seq = event.seq;
    let raw = pretty_json(&event.payload);
    let class = format!("event-row event-{}", event.kind.as_str());

    view! {
        <div class=class>
            <div class="event-head">
                <span class="event-kind">{kind}</span>
                <span class="event-agent">
                    {agent.map(|id| format!("agent {id}")).unwrap_or_default()}
                </span>
                <span class="event-time">{time}</span>
                <span class="event-seq">{format!("#{seq}")}</span>
            </div>
            {match summary {
                Some(summary) => {
                    view! { <div class="event-summary">{summary}</div> }.into_any()
                }
                None => {
                    view! {
                        <details class="event-raw">
                            <summary>"raw json"</summary>
                            <pre>{raw}</pre>
                        </details>
                    }
                        .into_any()
                }
            }}
        </div>
    }
}

#[component]
fn FollowupRow(proposal: FollowupProposal) -> impl IntoView {
    let state = expect_context::<AppState>();
    let ticket_id = proposal.ticket_id;
    let proposal_id = proposal.id;
    let status = proposal.status;
    let title = proposal.title.clone();
    let body = truncate(&proposal.body, 240);
    let ac_count = proposal.acceptance_criteria.len();
    let created = relative_time(proposal.created_at);

    let add = move |_| {
        let command = ClientCommand::AddFollowup {
            cmd_id: cmd_id(),
            ticket_id,
            proposal_id,
        };
        if send_ws(&command) {
            toast(state, ToastKind::Info, "Followup queued".to_string());
        } else {
            toast(state, ToastKind::Err, "Not connected".to_string());
        }
    };

    view! {
        <div class="proposal">
            <div class="proposal-head">
                <span class="proposal-title">{title}</span>
                <span class=format!("proposal-status status-{}", status.as_str())>
                    {proposal_status_label(status)}
                </span>
            </div>
            <div class="proposal-body">{body}</div>
            <div class="proposal-meta">
                <span>{format!("{ac_count} acceptance criteria")}</span>
                <span>{created}</span>
                <button
                    type="button"
                    class="small primary"
                    disabled=move || status != ProposalStatus::Proposed
                    on:click=move |ev| add(ev)
                >
                    "Add ticket"
                </button>
            </div>
        </div>
    }
}

#[component]
fn HarnessRow(proposal: HarnessChangeProposal) -> impl IntoView {
    let state = expect_context::<AppState>();
    let ticket_id = proposal.ticket_id;
    let proposal_id = proposal.id;
    let status = proposal.status;
    let summary = proposal.summary.clone();
    let files = proposal.files.clone();
    let created = relative_time(proposal.created_at);

    let approve = move |_| {
        let command = ClientCommand::ApproveHarnessChange {
            cmd_id: cmd_id(),
            ticket_id,
            proposal_id,
        };
        if send_ws(&command) {
            toast(
                state,
                ToastKind::Info,
                "Harness change approved".to_string(),
            );
        } else {
            toast(state, ToastKind::Err, "Not connected".to_string());
        }
    };

    view! {
        <div class="proposal">
            <div class="proposal-head">
                <span class="proposal-title">{summary}</span>
                <span class=format!("proposal-status status-{}", status.as_str())>
                    {proposal_status_label(status)}
                </span>
            </div>
            <div class="chips">
                {files
                    .into_iter()
                    .map(|file| view! { <span class="chip">{file}</span> })
                    .collect_view()}
            </div>
            <div class="proposal-meta">
                <span>{created}</span>
                <button
                    type="button"
                    class="small primary"
                    disabled=move || status != ProposalStatus::Proposed
                    on:click=move |ev| approve(ev)
                >
                    "Approve"
                </button>
            </div>
        </div>
    }
}

#[component]
fn ToastView() -> impl IntoView {
    let state = expect_context::<AppState>();
    view! {
        <div class="toast-wrap" aria-live="polite">
            <Show when=move || state.toast.get().is_some()>
                <div
                    class=move || {
                        match state.toast.get() {
                            Some(toast) => format!("toast toast-{}", toast.kind.class()),
                            None => "toast".to_string(),
                        }
                    }
                    on:click=move |_| state.toast.set(None)
                >
                    {move || state.toast.get().map(|toast| toast.text).unwrap_or_default()}
                </div>
            </Show>
        </div>
    }
}

fn now_secs() -> i64 {
    (js_sys::Date::now() / 1000.0) as i64
}

fn relative_time(timestamp: i64) -> String {
    let diff = now_secs().saturating_sub(timestamp);
    match diff {
        d if d <= 0 => "just now".to_string(),
        d if d < 45 => "just now".to_string(),
        d if d < 90 => "1m ago".to_string(),
        d if d < 3600 => format!("{}m ago", d / 60),
        d if d < 7200 => "1h ago".to_string(),
        d if d < 86_400 => format!("{}h ago", d / 3600),
        d if d < 172_800 => "1d ago".to_string(),
        d if d < 2_592_000 => format!("{}d ago", d / 86_400),
        _ => format_date(timestamp),
    }
}

fn format_date(timestamp: i64) -> String {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(timestamp as f64 * 1000.0));
    let iso = String::from(&date.to_iso_string());
    iso.get(..10).unwrap_or(&iso).to_string()
}

fn truncate(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_string();
    }
    let mut truncated: String = value.chars().take(max_chars).collect();
    truncated.push('…');
    truncated
}

fn parse_labels(raw: &str) -> Vec<String> {
    let mut labels: Vec<String> = Vec::new();
    for part in raw.split(',') {
        let label = part.trim();
        if label.is_empty() {
            continue;
        }
        if !labels.iter().any(|existing| existing == label) {
            labels.push(label.to_string());
        }
    }
    labels
}

fn pretty_json(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

fn conn_class(state: ConnState) -> &'static str {
    match state {
        ConnState::Connecting => "connecting",
        ConnState::Connected => "connected",
        ConnState::Disconnected => "disconnected",
    }
}

fn conn_label(state: ConnState) -> &'static str {
    match state {
        ConnState::Connecting => "Connecting…",
        ConnState::Connected => "Connected",
        ConnState::Disconnected => "Disconnected",
    }
}

fn status_label(status: TicketStatus) -> &'static str {
    match status {
        TicketStatus::Inbox => "Inbox",
        TicketStatus::Working => "Working",
        TicketStatus::Review => "Review",
        TicketStatus::Blocked => "Blocked",
        TicketStatus::Done => "Done",
    }
}

fn phase_label(phase: TicketPhase) -> &'static str {
    match phase {
        TicketPhase::Idle => "idle",
        TicketPhase::Curate => "curate",
        TicketPhase::Work => "work",
        TicketPhase::Verify => "verify",
        TicketPhase::Retro => "retro",
    }
}

fn priority_label(priority: Priority) -> &'static str {
    match priority {
        Priority::None => "None",
        Priority::Low => "Low",
        Priority::Medium => "Medium",
        Priority::High => "High",
        Priority::Urgent => "Urgent",
    }
}

fn agent_role_label(role: AgentRole) -> &'static str {
    match role {
        AgentRole::Coordinator => "Coordinator",
        AgentRole::Worker => "Worker",
        AgentRole::Reviewer => "Reviewer",
    }
}

fn agent_status_label(status: AgentStatus) -> &'static str {
    match status {
        AgentStatus::Starting => "Starting",
        AgentStatus::Running => "Running",
        AgentStatus::Waiting => "Waiting",
        AgentStatus::Completed => "Completed",
        AgentStatus::Failed => "Failed",
        AgentStatus::Killed => "Killed",
    }
}

fn proposal_status_label(status: ProposalStatus) -> &'static str {
    match status {
        ProposalStatus::Proposed => "Proposed",
        ProposalStatus::Approved => "Approved",
        ProposalStatus::Rejected => "Rejected",
        ProposalStatus::Applied => "Applied",
        ProposalStatus::Dismissed => "Dismissed",
    }
}

fn event_kind_label(kind: EventKind) -> &'static str {
    match kind {
        EventKind::TicketCreated => "ticket created",
        EventKind::StatusChanged => "status changed",
        EventKind::PhaseChanged => "phase changed",
        EventKind::Comment => "comment",
        EventKind::DescriptionEdited => "description edited",
        EventKind::TicketEdited => "ticket edited",
        EventKind::AgentSpawned => "agent spawned",
        EventKind::AgentStatus => "agent status",
        EventKind::AgentMessage => "agent message",
        EventKind::ToolCall => "tool call",
        EventKind::ToolResult => "tool result",
        EventKind::TimerSet => "timer set",
        EventKind::AgentKilled => "agent killed",
        EventKind::ReviewVerdict => "review verdict",
        EventKind::RetroQuestion => "retro question",
        EventKind::RetroAnswer => "retro answer",
        EventKind::HarnessChangeProposed => "harness proposed",
        EventKind::HarnessChangeApplied => "harness applied",
        EventKind::FollowupProposed => "followup proposed",
        EventKind::FollowupAdded => "followup added",
        EventKind::Error => "error",
    }
}

fn string_field(value: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        value.get(*key).and_then(|value| match value {
            Value::Null => None,
            Value::String(text) => {
                let text = text.trim().to_string();
                if text.is_empty() {
                    None
                } else {
                    Some(text)
                }
            }
            other => Some(other.to_string()),
        })
    })
}

fn display_status(value: &str) -> String {
    TicketStatus::parse(value)
        .map(|status| status_label(status).to_string())
        .unwrap_or_else(|| capitalize(value))
}

fn display_phase(value: &str) -> String {
    TicketPhase::parse(value)
        .map(|phase| phase_label(phase).to_string())
        .unwrap_or_else(|| capitalize(value))
}

fn capitalize(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn event_summary(event: &TicketEvent) -> Option<String> {
    let payload = &event.payload;
    match event.kind {
        EventKind::Comment => {
            string_field(payload, &["text", "message", "body", "comment", "content"])
                .map(|text| truncate(&text, 600))
        }
        EventKind::DescriptionEdited => Some("Description edited".to_string()),
        EventKind::TicketEdited => {
            let changed: Vec<String> = payload
                .get("changed")
                .and_then(|value| value.as_array())
                .map(|fields| {
                    fields
                        .iter()
                        .filter_map(|field| field.as_str())
                        .map(|field| field.replace('_', " "))
                        .collect()
                })
                .unwrap_or_default();
            if changed.is_empty() {
                Some("Ticket edited".to_string())
            } else {
                Some(format!("Ticket edited: {}", changed.join(", ")))
            }
        }
        EventKind::StatusChanged => {
            let from = string_field(payload, &["from", "old", "previous"])
                .map(|value| display_status(&value));
            let to =
                string_field(payload, &["to", "new", "status"]).map(|value| display_status(&value));
            match (from, to) {
                (Some(from), Some(to)) => Some(format!("{from} → {to}")),
                (None, Some(to)) => Some(format!("→ {to}")),
                (Some(from), None) => Some(format!("{from} → ?")),
                (None, None) => None,
            }
        }
        EventKind::PhaseChanged => {
            let from = string_field(payload, &["from", "old", "previous"])
                .map(|value| display_phase(&value));
            let to =
                string_field(payload, &["to", "new", "phase"]).map(|value| display_phase(&value));
            match (from, to) {
                (Some(from), Some(to)) => Some(format!("{from} → {to}")),
                (None, Some(to)) => Some(format!("→ {to}")),
                (Some(from), None) => Some(format!("{from} → ?")),
                (None, None) => None,
            }
        }
        EventKind::ToolCall => {
            let name = string_field(payload, &["tool", "name", "tool_name"])
                .unwrap_or_else(|| "tool call".to_string());
            let args = string_field(payload, &["args", "arguments", "input", "params", "detail"])
                .map(|args| truncate(&args, 180));
            Some(match args {
                Some(args) => format!("{name} {args}"),
                None => name,
            })
        }
        EventKind::ToolResult => {
            let name = string_field(payload, &["tool", "name", "tool_name"])
                .unwrap_or_else(|| "tool result".to_string());
            let result = string_field(
                payload,
                &["result", "output", "content", "stdout", "message"],
            )
            .map(|result| truncate(&result, 220));
            Some(match result {
                Some(result) => format!("{name}: {result}"),
                None => name,
            })
        }
        EventKind::ReviewVerdict => {
            let verdict = string_field(payload, &["verdict", "decision", "status", "result"]);
            let notes = string_field(
                payload,
                &["notes", "summary", "message", "reason", "comment"],
            )
            .map(|notes| truncate(&notes, 220));
            match (verdict, notes) {
                (Some(verdict), Some(notes)) => Some(format!("{} — {notes}", capitalize(&verdict))),
                (Some(verdict), None) => Some(capitalize(&verdict)),
                (None, Some(notes)) => Some(notes),
                (None, None) => None,
            }
        }
        EventKind::AgentSpawned => {
            let role = string_field(payload, &["role"])
                .map(|role| capitalize(&role))
                .unwrap_or_else(|| "Agent".to_string());
            let task = string_field(payload, &["task", "prompt", "summary"])
                .map(|task| truncate(&task, 200));
            Some(match task {
                Some(task) => format!("{role} spawned: {task}"),
                None => format!("{role} spawned"),
            })
        }
        EventKind::AgentStatus => {
            let role = string_field(payload, &["role"])
                .map(|role| capitalize(&role))
                .unwrap_or_else(|| "Agent".to_string());
            let status = string_field(payload, &["status", "to", "new"])
                .map(|status| capitalize(&status))
                .unwrap_or_else(|| "updated".to_string());
            Some(format!("{role} → {status}"))
        }
        EventKind::AgentKilled => {
            let reason =
                string_field(payload, &["reason", "message"]).map(|reason| truncate(&reason, 200));
            Some(match reason {
                Some(reason) => format!("Agent killed: {reason}"),
                None => "Agent killed".to_string(),
            })
        }
        EventKind::FollowupProposed => string_field(payload, &["title", "summary"])
            .map(|title| format!("Followup proposed: {}", truncate(&title, 180))),
        EventKind::HarnessChangeProposed => string_field(payload, &["summary", "title"])
            .map(|summary| format!("Harness change proposed: {}", truncate(&summary, 180))),
        _ => None,
    }
}
