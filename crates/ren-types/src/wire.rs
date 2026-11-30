//! WebSocket and REST wire types.

use serde::{Deserialize, Serialize};

use crate::domain::{
    AcceptanceCriterion, AgentRun, FollowupProposal, HarnessChangeProposal, Priority, Ticket,
    TicketEvent, TicketQuestion,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientCommand {
    Hello {
        #[serde(default)]
        last_event_id: Option<i64>,
    },
    Resume {
        after: i64,
    },
    CreateTicket {
        cmd_id: String,
        title: String,
        body: String,
        acceptance_criteria: Vec<AcceptanceCriterion>,
        #[serde(default)]
        priority: Priority,
        #[serde(default)]
        labels: Vec<String>,
    },
    EditTicket {
        cmd_id: String,
        ticket_id: i64,
        title: String,
        body: String,
        acceptance_criteria: Vec<AcceptanceCriterion>,
        #[serde(default)]
        priority: Priority,
        #[serde(default)]
        labels: Vec<String>,
    },
    StopTicket {
        cmd_id: String,
        ticket_id: i64,
        #[serde(default)]
        reason: Option<String>,
    },
    ReopenTicket {
        cmd_id: String,
        ticket_id: i64,
    },
    AnswerQuestion {
        cmd_id: String,
        ticket_id: i64,
        question_id: i64,
        answer: String,
    },
    Comment {
        cmd_id: String,
        ticket_id: i64,
        text: String,
    },
    ApproveHarnessChange {
        cmd_id: String,
        ticket_id: i64,
        proposal_id: i64,
    },
    AddFollowup {
        cmd_id: String,
        ticket_id: i64,
        proposal_id: i64,
    },
    SubscribeTicket {
        ticket_id: i64,
    },
    Ping,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
// WebSocket messages are constructed once per event, not in a hot loop.
#[allow(clippy::large_enum_variant)]
pub enum ServerMessage {
    Hello {
        event_id: i64,
    },
    Board {
        board: BoardView,
    },
    Ticket {
        ticket: TicketView,
    },
    Event {
        event: TicketEvent,
    },
    Delta {
        ticket_id: i64,
        agent_id: i64,
        text: String,
    },
    DeltaReset {
        ticket_id: i64,
        agent_id: i64,
    },
    Ack {
        cmd_id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    Error {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cmd_id: Option<String>,
        message: String,
    },
    Pong,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BoardView {
    pub tickets: Vec<Ticket>,
    pub event_id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TicketView {
    pub ticket: Ticket,
    pub agents: Vec<AgentRun>,
    pub events: Vec<TicketEvent>,
    pub questions: Vec<TicketQuestion>,
    pub followups: Vec<FollowupProposal>,
    pub harness_changes: Vec<HarnessChangeProposal>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateTicketRequest {
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub acceptance_criteria: Vec<AcceptanceCriterion>,
    #[serde(default)]
    pub priority: Priority,
    #[serde(default)]
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: String,
}
