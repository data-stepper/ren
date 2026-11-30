//! Core board and agent domain types.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TicketStatus {
    #[default]
    Inbox,
    Working,
    Review,
    Done,
    Blocked,
}

impl TicketStatus {
    pub const ALL: [TicketStatus; 5] = [
        Self::Inbox,
        Self::Working,
        Self::Review,
        Self::Done,
        Self::Blocked,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inbox => "inbox",
            Self::Working => "working",
            Self::Review => "review",
            Self::Done => "done",
            Self::Blocked => "blocked",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == value)
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Done)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TicketPhase {
    #[default]
    Idle,
    Curate,
    Work,
    Verify,
    Retro,
}

impl TicketPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Curate => "curate",
            Self::Work => "work",
            Self::Verify => "verify",
            Self::Retro => "retro",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [
            Self::Idle,
            Self::Curate,
            Self::Work,
            Self::Verify,
            Self::Retro,
        ]
        .into_iter()
        .find(|p| p.as_str() == value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceptanceCriterion {
    pub id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<String>,
}

impl AcceptanceCriterion {
    pub fn new(id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            verification: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    #[default]
    None,
    Low,
    Medium,
    High,
    Urgent,
}

impl Priority {
    pub const ALL: [Priority; 5] = [
        Self::None,
        Self::Low,
        Self::Medium,
        Self::High,
        Self::Urgent,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Urgent => "urgent",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.as_str() == value)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ticket {
    pub id: i64,
    pub title: String,
    pub body: String,
    pub acceptance_criteria: Vec<AcceptanceCriterion>,
    pub status: TicketStatus,
    pub phase: TicketPhase,
    #[serde(default)]
    pub priority: Priority,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_owner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_expires: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentRole {
    Coordinator,
    #[default]
    Worker,
    Reviewer,
}

impl AgentRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Coordinator => "coordinator",
            Self::Worker => "worker",
            Self::Reviewer => "reviewer",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [Self::Coordinator, Self::Worker, Self::Reviewer]
            .into_iter()
            .find(|r| r.as_str() == value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    #[default]
    Starting,
    Running,
    Waiting,
    Completed,
    Failed,
    Killed,
}

impl AgentStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Killed => "killed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [
            Self::Starting,
            Self::Running,
            Self::Waiting,
            Self::Completed,
            Self::Failed,
            Self::Killed,
        ]
        .into_iter()
        .find(|s| s.as_str() == value)
    }

    pub fn is_finished(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Killed)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentRun {
    pub id: i64,
    pub ticket_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<i64>,
    pub role: AgentRole,
    pub status: AgentStatus,
    pub task: String,
    pub system_prompt: String,
    pub model: String,
    pub tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<Value>,
    pub started_at: i64,
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    #[default]
    Proposed,
    Approved,
    Rejected,
    Applied,
    Dismissed,
}

impl ProposalStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Proposed => "proposed",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Applied => "applied",
            Self::Dismissed => "dismissed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [
            Self::Proposed,
            Self::Approved,
            Self::Rejected,
            Self::Applied,
            Self::Dismissed,
        ]
        .into_iter()
        .find(|s| s.as_str() == value)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FollowupProposal {
    pub id: i64,
    pub ticket_id: i64,
    pub title: String,
    pub body: String,
    pub acceptance_criteria: Vec<AcceptanceCriterion>,
    pub status: ProposalStatus,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HarnessChangeProposal {
    pub id: i64,
    pub ticket_id: i64,
    pub summary: String,
    pub files: Vec<String>,
    pub status: ProposalStatus,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TicketQuestion {
    pub id: i64,
    pub ticket_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<i64>,
    pub question: String,
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    TicketCreated,
    StatusChanged,
    PhaseChanged,
    Comment,
    DescriptionEdited,
    TicketEdited,
    AgentSpawned,
    AgentStatus,
    AgentMessage,
    ToolCall,
    ToolResult,
    TimerSet,
    AgentKilled,
    ReviewVerdict,
    RetroQuestion,
    RetroAnswer,
    HarnessChangeProposed,
    HarnessChangeApplied,
    FollowupProposed,
    FollowupAdded,
    Error,
}

impl EventKind {
    pub const ALL: [EventKind; 21] = [
        Self::TicketCreated,
        Self::StatusChanged,
        Self::PhaseChanged,
        Self::Comment,
        Self::DescriptionEdited,
        Self::TicketEdited,
        Self::AgentSpawned,
        Self::AgentStatus,
        Self::AgentMessage,
        Self::ToolCall,
        Self::ToolResult,
        Self::TimerSet,
        Self::AgentKilled,
        Self::ReviewVerdict,
        Self::RetroQuestion,
        Self::RetroAnswer,
        Self::HarnessChangeProposed,
        Self::HarnessChangeApplied,
        Self::FollowupProposed,
        Self::FollowupAdded,
        Self::Error,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::TicketCreated => "ticket_created",
            Self::StatusChanged => "status_changed",
            Self::PhaseChanged => "phase_changed",
            Self::Comment => "comment",
            Self::DescriptionEdited => "description_edited",
            Self::TicketEdited => "ticket_edited",
            Self::AgentSpawned => "agent_spawned",
            Self::AgentStatus => "agent_status",
            Self::AgentMessage => "agent_message",
            Self::ToolCall => "tool_call",
            Self::ToolResult => "tool_result",
            Self::TimerSet => "timer_set",
            Self::AgentKilled => "agent_killed",
            Self::ReviewVerdict => "review_verdict",
            Self::RetroQuestion => "retro_question",
            Self::RetroAnswer => "retro_answer",
            Self::HarnessChangeProposed => "harness_change_proposed",
            Self::HarnessChangeApplied => "harness_change_applied",
            Self::FollowupProposed => "followup_proposed",
            Self::FollowupAdded => "followup_added",
            Self::Error => "error",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == value)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TicketEvent {
    pub id: i64,
    pub ticket_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<i64>,
    pub seq: i64,
    pub kind: EventKind,
    pub payload: Value,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HumanInteraction {
    pub id: i64,
    pub ticket_id: i64,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub before: Value,
    pub after: Value,
    pub created_at: i64,
}
