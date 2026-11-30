//! Agent runtime: coordinator, subagent, reviewer, timers, and cancellation.

pub mod coordinator;
pub mod subagent;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use ren_types::{AgentRole, AgentStatus, EventKind, ServerMessage, TicketStatus, TicketView};
use serde_json::{json, Value};
use tokio::sync::{broadcast, oneshot, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::config::LoadedConfig;
use crate::llm::ChatClient;
use crate::store::Store;
use crate::tools::{McpManager, ToolRegistry};

pub struct AgentHandle {
    pub agent_id: i64,
    pub ticket_id: i64,
    pub role: AgentRole,
    pub cancel: CancellationToken,
    pub status: Arc<Mutex<AgentStatus>>,
}

pub struct Runtime {
    pub store: Arc<Store>,
    pub config: Arc<LoadedConfig>,
    pub client: Arc<dyn ChatClient>,
    pub events: broadcast::Sender<ServerMessage>,
    pub tools: ToolRegistry,
    pub agents: Mutex<HashMap<i64, AgentHandle>>,
    pub waiters: Mutex<HashMap<i64, oneshot::Sender<String>>>,
    pub active_tickets: Mutex<HashSet<i64>>,
    pub permits: Arc<Semaphore>,
    pub _mcp: Option<McpManager>,
}

impl Runtime {
    pub async fn new(
        store: Arc<Store>,
        config: Arc<LoadedConfig>,
        client: Arc<dyn ChatClient>,
        events: broadcast::Sender<ServerMessage>,
    ) -> Arc<Self> {
        let mut tools = ToolRegistry::builtin(config.workflow.bash.allow.clone());
        let mcp = match crate::tools::connect_all(&config.tools).await {
            Ok((manager, mcp_tools)) => {
                for tool in mcp_tools {
                    tools.insert(tool);
                }
                Some(manager)
            }
            Err(error) => {
                tracing::warn!(%error, "MCP discovery failed");
                None
            }
        };
        let max_tickets = config.workflow.limits.max_concurrent_tickets.max(1);
        Arc::new(Self {
            store,
            config,
            client,
            events,
            tools,
            agents: Mutex::new(HashMap::new()),
            waiters: Mutex::new(HashMap::new()),
            active_tickets: Mutex::new(HashSet::new()),
            permits: Arc::new(Semaphore::new(max_tickets)),
            _mcp: mcp,
        })
    }

    pub fn emit(
        &self,
        ticket_id: i64,
        agent_id: Option<i64>,
        kind: EventKind,
        payload: Value,
    ) -> Result<ren_types::TicketEvent> {
        let event = self
            .store
            .append_event(ticket_id, agent_id, kind, payload)?;
        let _ = self.events.send(ServerMessage::Event {
            event: event.clone(),
        });
        Ok(event)
    }

    pub fn broadcast_board(&self) {
        if let Ok(board) = self.store.board() {
            let _ = self.events.send(ServerMessage::Board { board });
        }
    }

    pub fn broadcast_ticket(&self, ticket_id: i64) {
        if let Ok(Some(view)) = self.store.ticket_view(ticket_id, 200) {
            let _ = self.events.send(ServerMessage::Ticket { ticket: view });
        }
    }

    pub fn ticket_view(&self, ticket_id: i64) -> Result<Option<TicketView>> {
        self.store.ticket_view(ticket_id, 200)
    }

    pub fn delta(&self, ticket_id: i64, agent_id: i64, text: &str) {
        let _ = self.events.send(ServerMessage::Delta {
            ticket_id,
            agent_id,
            text: text.to_string(),
        });
    }

    pub fn delta_reset(&self, ticket_id: i64, agent_id: i64) {
        let _ = self.events.send(ServerMessage::DeltaReset {
            ticket_id,
            agent_id,
        });
    }

    pub fn register_waiter(&self, question_id: i64) -> oneshot::Receiver<String> {
        let (tx, rx) = oneshot::channel();
        self.waiters.lock().unwrap().insert(question_id, tx);
        rx
    }

    pub fn take_waiter(&self, question_id: i64) -> Option<oneshot::Sender<String>> {
        self.waiters.lock().unwrap().remove(&question_id)
    }

    pub fn insert_agent(&self, handle: AgentHandle) {
        let mut agents = self.agents.lock().unwrap();
        agents.insert(handle.agent_id, handle);
    }

    pub fn remove_agent(&self, agent_id: i64) {
        self.agents.lock().unwrap().remove(&agent_id);
    }

    pub fn agent_status(&self, agent_id: i64) -> Option<AgentStatus> {
        self.agents
            .lock()
            .unwrap()
            .get(&agent_id)
            .map(|handle| *handle.status.lock().unwrap())
    }

    pub fn cancel_ticket_agents(&self, ticket_id: i64) {
        let agents = self.agents.lock().unwrap();
        for handle in agents.values() {
            if handle.ticket_id == ticket_id {
                handle.cancel.cancel();
            }
        }
    }

    pub async fn start_ticket(self: &Arc<Self>, ticket_id: i64) -> Result<()> {
        {
            let mut active = self.active_tickets.lock().unwrap();
            if !active.insert(ticket_id) {
                return Ok(());
            }
        }
        let owner = format!("coordinator-{ticket_id}");
        let claimed = self.store.claim_ticket_id(ticket_id, &owner, 3_600)?;
        if claimed.is_none() {
            self.active_tickets.lock().unwrap().remove(&ticket_id);
            return Ok(());
        }
        self.emit(
            ticket_id,
            None,
            EventKind::StatusChanged,
            json!({ "status": "working", "phase": "work", "reason": "coordinator claimed ticket" }),
        )?;
        self.broadcast_board();
        coordinator::spawn(self.clone(), ticket_id);
        Ok(())
    }

    pub fn stop_ticket(&self, ticket_id: i64, reason: Option<&str>) -> Result<()> {
        self.cancel_ticket_agents(ticket_id);
        self.active_tickets.lock().unwrap().remove(&ticket_id);
        self.store.update_status(
            ticket_id,
            TicketStatus::Blocked,
            ren_types::TicketPhase::Idle,
        )?;
        self.emit(
            ticket_id,
            None,
            EventKind::StatusChanged,
            json!({
                "status": "blocked",
                "phase": "idle",
                "reason": reason.unwrap_or("stopped by human")
            }),
        )?;
        self.broadcast_board();
        self.broadcast_ticket(ticket_id);
        Ok(())
    }

    pub async fn reopen_ticket(self: &Arc<Self>, ticket_id: i64) -> Result<()> {
        self.cancel_ticket_agents(ticket_id);
        self.active_tickets.lock().unwrap().remove(&ticket_id);
        self.store
            .update_status(ticket_id, TicketStatus::Inbox, ren_types::TicketPhase::Idle)?;
        self.emit(
            ticket_id,
            None,
            EventKind::StatusChanged,
            json!({ "status": "inbox", "phase": "idle", "reason": "reopened by human" }),
        )?;
        self.broadcast_board();
        self.start_ticket(ticket_id).await
    }

    pub fn answer_question(&self, ticket_id: i64, question_id: i64, answer: String) -> Result<()> {
        let question = self.store.answer_question(question_id, &answer)?;
        if question.is_none() {
            anyhow::bail!("question {question_id} does not exist");
        }
        if let Some(sender) = self.take_waiter(question_id) {
            let _ = sender.send(answer.clone());
        }
        self.emit(
            ticket_id,
            None,
            EventKind::RetroAnswer,
            json!({ "question_id": question_id, "answer": answer }),
        )?;
        if let Some(ticket) = self.store.get_ticket(ticket_id)? {
            if ticket.status == TicketStatus::Blocked {
                let restored = match ticket.phase {
                    ren_types::TicketPhase::Verify | ren_types::TicketPhase::Retro => {
                        TicketStatus::Review
                    }
                    _ => TicketStatus::Working,
                };
                self.store
                    .update_status(ticket_id, restored, ticket.phase)?;
                self.emit(
                    ticket_id,
                    None,
                    EventKind::StatusChanged,
                    json!({
                        "status": restored.as_str(),
                        "phase": ticket.phase.as_str(),
                        "reason": "human answered"
                    }),
                )?;
            }
        }
        self.broadcast_board();
        self.broadcast_ticket(ticket_id);
        Ok(())
    }
}
