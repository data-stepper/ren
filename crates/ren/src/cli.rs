//! Command line: local server, ticket commands, and config schema.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use ren_types::{
    AcceptanceCriterion, ClientCommand, CreateTicketRequest, Priority, Ticket, TicketStatus,
    WorkflowConfig,
};
use serde::Deserialize;
use tokio::sync::broadcast;

use crate::agent::Runtime;
use crate::config::{self, LoadedConfig};
use crate::llm::{ChatClient, OpenRouterClient, ScriptedClient};
use crate::server::{self, AppState};
use crate::store::Store;

#[derive(Debug, Parser)]
#[command(
    name = "ren",
    version,
    about = "A human-first kanban board with a coordinator agent"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Start the local board server and open the browser.
    Serve {
        #[arg(long)]
        port: Option<u16>,
        #[arg(long)]
        no_open: bool,
    },
    /// Create a ticket from the shell.
    Add {
        title: String,
        #[arg(long, default_value = "")]
        body: String,
        /// Acceptance criterion. Repeat for each criterion.
        #[arg(long = "ac")]
        acceptance: Vec<String>,
    },
    /// Print the board in the terminal.
    List,
    /// Stop a ticket and its agents.
    Stop {
        id: i64,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Reopen a ticket in the inbox.
    Reopen { id: i64 },
    /// Print configuration JSON schemas.
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
}

#[derive(Debug, Subcommand)]
enum ConfigAction {
    Schema,
    ToolsSchema,
}

pub async fn run() -> Result<()> {
    let cli = Cli::parse();
    let root = std::env::current_dir().context("reading current directory")?;
    match cli.command.unwrap_or(Command::Serve {
        port: None,
        no_open: false,
    }) {
        Command::Config { action } => {
            let value = match action {
                ConfigAction::Schema => config::schema_json(),
                ConfigAction::ToolsSchema => config::tools_schema_json(),
            };
            println!("{}", serde_json::to_string_pretty(&value)?);
            Ok(())
        }
        Command::Serve { port, no_open } => serve(root, port, no_open).await,
        Command::Add {
            title,
            body,
            acceptance,
        } => add(&root, title, body, acceptance).await,
        Command::List => list(&root).await,
        Command::Stop { id, reason } => stop(&root, id, reason).await,
        Command::Reopen { id } => reopen(&root, id).await,
    }
}

async fn serve(root: PathBuf, port: Option<u16>, no_open: bool) -> Result<()> {
    let loaded = Arc::new(config::load(&root)?);
    let _trace = crate::trace::init(&loaded.ren_dir)?;
    if let Some(port) = port {
        // WorkflowConfig is cloned through LoadedConfig; adjust a local copy.
        let mut workflow = loaded.workflow.clone();
        workflow.server.port = port;
        let loaded = Arc::new(LoadedConfig {
            root: loaded.root.clone(),
            ren_dir: loaded.ren_dir.clone(),
            db_path: loaded.db_path.clone(),
            workflow,
            tools: loaded.tools.clone(),
            coordinator_md: loaded.coordinator_md.clone(),
        });
        return serve_with(loaded, no_open).await;
    }
    serve_with(loaded, no_open).await
}

async fn serve_with(mut loaded: Arc<LoadedConfig>, no_open: bool) -> Result<()> {
    if no_open {
        let mut workflow: WorkflowConfig = loaded.workflow.clone();
        workflow.server.open_browser = false;
        loaded = Arc::new(LoadedConfig {
            root: loaded.root.clone(),
            ren_dir: loaded.ren_dir.clone(),
            db_path: loaded.db_path.clone(),
            workflow,
            tools: loaded.tools.clone(),
            coordinator_md: loaded.coordinator_md.clone(),
        });
    }
    let store = Arc::new(Store::open(&loaded.db_path)?);
    let (events, _) = broadcast::channel(2_048);
    let client = build_client(&loaded);
    let runtime = Runtime::new(store.clone(), loaded.clone(), client, events.clone()).await;
    let state = AppState {
        store,
        config: loaded,
        runtime: runtime.clone(),
        events,
    };

    let _ = state.store.fail_running_agents();
    let orphaned = state.store.requeue_all_working()?;
    for ticket_id in orphaned {
        let _ = runtime.emit(
            ticket_id,
            None,
            ren_types::EventKind::StatusChanged,
            serde_json::json!({ "status": "inbox", "phase": "idle", "reason": "orphaned by restart; requeued" }),
        );
        let _ = runtime.start_ticket(ticket_id).await;
    }

    server::serve(state).await
}

fn build_client(loaded: &LoadedConfig) -> Arc<dyn ChatClient> {
    match OpenRouterClient::from_env(&loaded.workflow.models.api_url) {
        Ok(client) => Arc::new(client),
        Err(error) => {
            tracing::warn!(%error, "no model API key; tickets will block when the agent starts");
            Arc::new(ScriptedClient::new(Vec::new()))
        }
    }
}

#[derive(Debug, Deserialize)]
struct ServerFile {
    url: String,
}

fn read_server_file(root: &Path) -> Option<ServerFile> {
    let path = root.join(".ren").join("server.json");
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

async fn health(url: &str) -> bool {
    let endpoint = format!("{url}/api/health");
    matches!(
        tokio::time::timeout(Duration::from_millis(500), reqwest::get(endpoint)).await,
        Ok(Ok(response)) if response.status().is_success()
    )
}

async fn ensure_server(root: &Path) -> Result<String> {
    if let Some(server) = read_server_file(root) {
        if health(&server.url).await {
            return Ok(server.url);
        }
    }
    let exe = std::env::current_exe().context("locating the ren executable")?;
    std::process::Command::new(exe)
        .arg("serve")
        .arg("--no-open")
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("starting the background ren server")?;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if let Some(server) = read_server_file(root) {
            if health(&server.url).await {
                return Ok(server.url);
            }
        }
    }
    anyhow::bail!("ren server did not become healthy in time")
}

async fn add(root: &Path, title: String, body: String, acceptance: Vec<String>) -> Result<()> {
    if acceptance.is_empty() {
        anyhow::bail!("add at least one --ac \"criterion\" so the coordinator has a contract");
    }
    let criteria = acceptance
        .into_iter()
        .enumerate()
        .map(|(index, text)| AcceptanceCriterion::new(format!("AC{}", index + 1), text))
        .collect::<Vec<_>>();
    let url = ensure_server(root).await?;
    let request = CreateTicketRequest {
        title,
        body,
        acceptance_criteria: criteria,
        priority: Priority::None,
        labels: Vec::new(),
    };
    let response = reqwest::Client::new()
        .post(format!("{url}/api/tickets"))
        .json(&request)
        .send()
        .await
        .context("posting ticket")?;
    let status = response.status();
    if !status.is_success() {
        anyhow::bail!("server returned {status}: {}", response.text().await?);
    }
    let ticket: Ticket = response.json().await.context("decoding ticket")?;
    println!(
        "created #{} {} [{}]",
        ticket.id,
        ticket.title,
        ticket.status.as_str()
    );
    Ok(())
}

async fn list(root: &Path) -> Result<()> {
    if let Some(server) = read_server_file(root) {
        if health(&server.url).await {
            let response = reqwest::get(format!("{}/api/board", server.url))
                .await
                .context("fetching board")?;
            if response.status().is_success() {
                let board: ren_types::BoardView = response.json().await?;
                print_board(&board.tickets);
                return Ok(());
            }
        }
    }
    let loaded = config::load(root)?;
    let store = Store::open(&loaded.db_path)?;
    print_board(&store.list_tickets()?);
    Ok(())
}

fn print_board(tickets: &[Ticket]) {
    for status in TicketStatus::ALL {
        let group: Vec<&Ticket> = tickets
            .iter()
            .filter(|ticket| ticket.status == status)
            .collect();
        println!("{} ({})", status.as_str().to_uppercase(), group.len());
        for ticket in group {
            println!(
                "  #{:<4} {}  [{}]",
                ticket.id,
                ticket.title,
                ticket.phase.as_str()
            );
        }
    }
}

async fn stop(root: &Path, id: i64, reason: Option<String>) -> Result<()> {
    if let Some(server) = read_server_file(root) {
        if health(&server.url).await {
            let response = reqwest::Client::new()
                .post(format!("{}/api/tickets/{id}/stop", server.url))
                .json(&serde_json::json!({ "reason": reason.unwrap_or_else(|| "stopped from cli".into()) }))
                .send()
                .await?;
            if response.status().is_success() {
                println!("stopped #{id}");
                return Ok(());
            }
        }
    }
    let loaded = config::load(root)?;
    let store = Store::open(&loaded.db_path)?;
    store.update_status(id, TicketStatus::Blocked, ren_types::TicketPhase::Idle)?;
    println!("stopped #{id}");
    Ok(())
}

async fn reopen(root: &Path, id: i64) -> Result<()> {
    if let Some(server) = read_server_file(root) {
        if health(&server.url).await {
            let response = reqwest::Client::new()
                .post(format!("{}/api/tickets/{id}/reopen", server.url))
                .send()
                .await?;
            if response.status().is_success() {
                println!("reopened #{id}");
                return Ok(());
            }
        }
    }
    let loaded = config::load(root)?;
    let store = Store::open(&loaded.db_path)?;
    store.update_status(id, TicketStatus::Inbox, ren_types::TicketPhase::Idle)?;
    println!("reopened #{id}");
    Ok(())
}

#[allow(dead_code)]
fn _command_type(_: &ClientCommand) {}
