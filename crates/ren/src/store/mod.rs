//! SQLite-backed board store: tickets, events, agents, questions, proposals.
//!
//! One connection behind a mutex is enough for a single-user local board.
//! WAL mode plus `busy_timeout` keeps concurrent agent tasks civil.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use anyhow::{anyhow, Context, Result};
use ren_types::*;
use rusqlite::{params, Connection, Row};
use serde_json::Value;

const TICKET_COLS: &str = "id, title, body, acceptance_criteria_json, status, phase, \
     priority, labels_json, worktree_path, lease_owner, lease_expires, created_at, updated_at";

const EVENT_COLS: &str = "id, ticket_id, agent_id, seq, kind, payload_json, created_at";

const AGENT_COLS: &str = "id, ticket_id, parent_id, role, status, task, system_prompt, \
     model, tools_json, report_json, started_at, updated_at, ended_at";

const QUESTION_COLS: &str =
    "id, ticket_id, agent_id, question, options_json, answer, created_at, answered_at";

const FOLLOWUP_COLS: &str = "id, ticket_id, title, body, acceptance_criteria_json, \
     status, created_at";

const HARNESS_COLS: &str = "id, ticket_id, summary, files_json, status, created_at";

const SCHEMA_V1: &str = r#"
CREATE TABLE tickets (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    acceptance_criteria_json TEXT NOT NULL,
    status TEXT NOT NULL,
    phase TEXT NOT NULL,
    worktree_path TEXT,
    lease_owner TEXT,
    lease_expires INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE ticket_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    ticket_id INTEGER NOT NULL,
    agent_id INTEGER,
    seq INTEGER NOT NULL,
    kind TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE agent_runs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    ticket_id INTEGER NOT NULL,
    parent_id INTEGER,
    role TEXT NOT NULL,
    status TEXT NOT NULL,
    task TEXT NOT NULL,
    system_prompt TEXT NOT NULL,
    model TEXT NOT NULL,
    tools_json TEXT NOT NULL,
    report_json TEXT,
    started_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    ended_at INTEGER
);

CREATE TABLE questions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    ticket_id INTEGER NOT NULL,
    agent_id INTEGER,
    question TEXT NOT NULL,
    options_json TEXT NOT NULL,
    answer TEXT,
    created_at INTEGER NOT NULL,
    answered_at INTEGER
);

CREATE TABLE followup_proposals (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    ticket_id INTEGER NOT NULL,
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    acceptance_criteria_json TEXT NOT NULL,
    status TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE harness_change_proposals (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    ticket_id INTEGER NOT NULL,
    summary TEXT NOT NULL,
    files_json TEXT NOT NULL,
    status TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE INDEX idx_ticket_events_ticket_seq ON ticket_events(ticket_id, seq);
CREATE INDEX idx_agent_runs_ticket ON agent_runs(ticket_id);
"#;

const SCHEMA_V2: &str = r#"
ALTER TABLE tickets ADD COLUMN priority TEXT NOT NULL DEFAULT 'none';
ALTER TABLE tickets ADD COLUMN labels_json TEXT NOT NULL DEFAULT '[]';

CREATE TABLE human_interactions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    ticket_id INTEGER NOT NULL,
    action TEXT NOT NULL,
    target TEXT,
    before_json TEXT NOT NULL,
    after_json TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_human_interactions_ticket
    ON human_interactions(ticket_id);
"#;

pub struct Store {
    conn: Mutex<Connection>,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let mut conn = Connection::open(path)
            .with_context(|| format!("opening sqlite database {}", path.display()))?;
        configure(&mut conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn in_memory() -> Result<Self> {
        let mut conn = Connection::open_in_memory().context("opening in-memory sqlite database")?;
        configure(&mut conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn conn(&self) -> Result<MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|_| anyhow!("store connection mutex poisoned"))
    }

    pub fn create_ticket(
        &self,
        title: &str,
        body: &str,
        acceptance_criteria: Vec<AcceptanceCriterion>,
    ) -> Result<Ticket> {
        self.create_ticket_with(title, body, acceptance_criteria, Priority::None, Vec::new())
    }

    pub fn create_ticket_with(
        &self,
        title: &str,
        body: &str,
        acceptance_criteria: Vec<AcceptanceCriterion>,
        priority: Priority,
        labels: Vec<String>,
    ) -> Result<Ticket> {
        let now = crate::now_secs();
        let ac_json = serde_json::to_string(&acceptance_criteria)
            .context("serializing acceptance criteria")?;
        let labels_json = serde_json::to_string(&labels).context("serializing labels")?;
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO tickets (title, body, acceptance_criteria_json, status, phase, \
             priority, labels_json, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
            params![
                title,
                body,
                ac_json,
                TicketStatus::Inbox.as_str(),
                TicketPhase::Idle.as_str(),
                priority.as_str(),
                labels_json,
                now
            ],
        )
        .context("inserting ticket")?;
        let id = conn.last_insert_rowid();
        fetch_ticket(&conn, id)?.ok_or_else(|| anyhow!("ticket {id} disappeared after insert"))
    }

    pub fn get_ticket(&self, id: i64) -> Result<Option<Ticket>> {
        let conn = self.conn()?;
        fetch_ticket(&conn, id)
    }

    pub fn list_tickets(&self) -> Result<Vec<Ticket>> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {TICKET_COLS} FROM tickets ORDER BY updated_at DESC, id DESC"
            ))
            .context("preparing ticket list query")?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(row_to_ticket(row)?);
        }
        Ok(out)
    }

    pub fn update_status(
        &self,
        id: i64,
        status: TicketStatus,
        phase: TicketPhase,
    ) -> Result<Ticket> {
        let now = crate::now_secs();
        let conn = self.conn()?;
        conn.execute(
            "UPDATE tickets SET status = ?1, phase = ?2, updated_at = ?3 WHERE id = ?4",
            params![status.as_str(), phase.as_str(), now, id],
        )
        .context("updating ticket status")?;
        fetch_ticket(&conn, id)?.ok_or_else(|| anyhow!("ticket {id} not found"))
    }

    pub fn update_description(&self, id: i64, body: &str) -> Result<Ticket> {
        let now = crate::now_secs();
        let conn = self.conn()?;
        conn.execute(
            "UPDATE tickets SET body = ?1, updated_at = ?2 WHERE id = ?3",
            params![body, now, id],
        )
        .context("updating ticket description")?;
        fetch_ticket(&conn, id)?.ok_or_else(|| anyhow!("ticket {id} not found"))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_ticket(
        &self,
        id: i64,
        title: &str,
        body: &str,
        acceptance_criteria: Vec<AcceptanceCriterion>,
        priority: Priority,
        labels: Vec<String>,
    ) -> Result<Ticket> {
        let now = crate::now_secs();
        let ac_json = serde_json::to_string(&acceptance_criteria)
            .context("serializing acceptance criteria")?;
        let labels_json = serde_json::to_string(&labels).context("serializing labels")?;
        let conn = self.conn()?;
        conn.execute(
            "UPDATE tickets SET title = ?1, body = ?2, acceptance_criteria_json = ?3, \
             priority = ?4, labels_json = ?5, updated_at = ?6 WHERE id = ?7",
            params![
                title,
                body,
                ac_json,
                priority.as_str(),
                labels_json,
                now,
                id
            ],
        )
        .context("updating ticket")?;
        fetch_ticket(&conn, id)?.ok_or_else(|| anyhow!("ticket {id} not found"))
    }

    pub fn record_human_interaction(
        &self,
        ticket_id: i64,
        action: &str,
        target: Option<&str>,
        before: &Value,
        after: &Value,
    ) -> Result<HumanInteraction> {
        let now = crate::now_secs();
        let before_json = serde_json::to_string(before).context("serializing before state")?;
        let after_json = serde_json::to_string(after).context("serializing after state")?;
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO human_interactions \
             (ticket_id, action, target, before_json, after_json, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![ticket_id, action, target, before_json, after_json, now],
        )
        .context("recording human interaction")?;
        let id = conn.last_insert_rowid();
        Ok(HumanInteraction {
            id,
            ticket_id,
            action: action.to_string(),
            target: target.map(str::to_string),
            before: before.clone(),
            after: after.clone(),
            created_at: now,
        })
    }

    pub fn list_human_interactions(
        &self,
        ticket_id: i64,
        limit: i64,
    ) -> Result<Vec<HumanInteraction>> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, ticket_id, action, target, before_json, after_json, created_at \
                 FROM human_interactions WHERE ticket_id = ?1 ORDER BY id DESC LIMIT ?2",
            )
            .context("preparing human interaction query")?;
        let mut rows = stmt.query(params![ticket_id, limit])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let before_json: String = row.get("before_json")?;
            let after_json: String = row.get("after_json")?;
            out.push(HumanInteraction {
                id: row.get("id")?,
                ticket_id: row.get("ticket_id")?,
                action: row.get("action")?,
                target: row.get("target")?,
                before: parse_json_column(&before_json, "human interaction before")?,
                after: parse_json_column(&after_json, "human interaction after")?,
                created_at: row.get("created_at")?,
            });
        }
        Ok(out)
    }

    pub fn set_phase(&self, id: i64, phase: TicketPhase) -> Result<Ticket> {
        let now = crate::now_secs();
        let conn = self.conn()?;
        conn.execute(
            "UPDATE tickets SET phase = ?1, updated_at = ?2 WHERE id = ?3",
            params![phase.as_str(), now, id],
        )
        .context("updating ticket phase")?;
        fetch_ticket(&conn, id)?.ok_or_else(|| anyhow!("ticket {id} not found"))
    }

    pub fn claim_ticket(&self, owner: &str, lease_secs: i64) -> Result<Option<Ticket>> {
        let now = crate::now_secs();
        let mut conn = self.conn()?;
        let tx = conn.transaction().context("starting claim transaction")?;
        let candidate = {
            let mut stmt = tx
                .prepare(
                    "SELECT id FROM tickets \
                     WHERE status = 'inbox' AND (lease_expires IS NULL OR lease_expires < ?1) \
                     ORDER BY created_at ASC, id ASC LIMIT 1",
                )
                .context("preparing claim candidate query")?;
            let mut rows = stmt.query([now])?;
            match rows.next()? {
                Some(row) => Some(row.get::<_, i64>(0)?),
                None => None,
            }
        };
        let Some(id) = candidate else {
            tx.commit().context("committing empty claim transaction")?;
            return Ok(None);
        };
        let claimed = claim_specific(&tx, id, owner, now, lease_secs)?;
        tx.commit().context("committing claim transaction")?;
        Ok(claimed)
    }

    pub fn claim_ticket_id(&self, id: i64, owner: &str, lease_secs: i64) -> Result<Option<Ticket>> {
        let now = crate::now_secs();
        let mut conn = self.conn()?;
        let tx = conn.transaction().context("starting claim transaction")?;
        let claimed = claim_specific(&tx, id, owner, now, lease_secs)?;
        tx.commit().context("committing claim transaction")?;
        Ok(claimed)
    }

    /// On a single-process boot, every `working` ticket is orphaned: there is
    /// no other coordinator that could still own its lease.
    pub fn requeue_all_working(&self) -> Result<Vec<i64>> {
        let now = crate::now_secs();
        let mut conn = self.conn()?;
        let tx = conn.transaction().context("starting requeue transaction")?;
        let mut ids = Vec::new();
        {
            let mut stmt = tx
                .prepare("SELECT id FROM tickets WHERE status = 'working' ORDER BY id")
                .context("selecting orphaned working tickets")?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                ids.push(row.get::<_, i64>(0)?);
            }
        }
        for id in &ids {
            tx.execute(
                "UPDATE tickets SET status = 'inbox', phase = 'idle', lease_owner = NULL, \
                 lease_expires = NULL, updated_at = ?2 WHERE id = ?1",
                params![id, now],
            )
            .context("requeueing working ticket")?;
        }
        tx.commit().context("committing requeue transaction")?;
        Ok(ids)
    }

    /// Mark agents left running by a previous process as failed.
    pub fn fail_running_agents(&self) -> Result<usize> {
        let now = crate::now_secs();
        let conn = self.conn()?;
        conn.execute(
            "UPDATE agent_runs SET status = 'failed', updated_at = ?1, ended_at = ?1 \
             WHERE status IN ('starting', 'running', 'waiting')",
            params![now],
        )
        .context("failing stale agent runs")
    }

    pub fn requeue_expired(&self, now: i64) -> Result<Vec<i64>> {
        let mut conn = self.conn()?;
        let tx = conn.transaction().context("starting requeue transaction")?;
        let ids = {
            let mut stmt = tx
                .prepare(
                    "UPDATE tickets \
                     SET status = 'inbox', phase = 'idle', lease_owner = NULL, \
                         lease_expires = NULL, updated_at = ?1 \
                     WHERE status = 'working' AND lease_expires IS NOT NULL \
                         AND lease_expires < ?1 \
                     RETURNING id",
                )
                .context("preparing requeue statement")?;
            let mut rows = stmt.query([now])?;
            let mut ids = Vec::new();
            while let Some(row) = rows.next()? {
                ids.push(row.get::<_, i64>(0)?);
            }
            ids
        };
        tx.commit().context("committing requeue transaction")?;
        Ok(ids)
    }

    pub fn append_event(
        &self,
        ticket_id: i64,
        agent_id: Option<i64>,
        kind: EventKind,
        payload: Value,
    ) -> Result<TicketEvent> {
        let now = crate::now_secs();
        let payload_json = serde_json::to_string(&payload).context("serializing event payload")?;
        let mut conn = self.conn()?;
        let tx = conn
            .transaction()
            .context("starting append_event transaction")?;
        let seq: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) + 1 FROM ticket_events WHERE ticket_id = ?1",
                [ticket_id],
                |row| row.get(0),
            )
            .context("computing next event sequence")?;
        tx.execute(
            "INSERT INTO ticket_events (ticket_id, agent_id, seq, kind, payload_json, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![ticket_id, agent_id, seq, kind.as_str(), payload_json, now],
        )
        .context("inserting event")?;
        let id = tx.last_insert_rowid();
        let event =
            fetch_event(&tx, id)?.ok_or_else(|| anyhow!("event {id} disappeared after insert"))?;
        tx.commit().context("committing append_event transaction")?;
        Ok(event)
    }

    pub fn list_events(
        &self,
        ticket_id: i64,
        after_seq: i64,
        limit: i64,
    ) -> Result<Vec<TicketEvent>> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {EVENT_COLS} FROM ticket_events \
                 WHERE ticket_id = ?1 AND seq > ?2 ORDER BY seq ASC LIMIT ?3"
            ))
            .context("preparing event list query")?;
        let mut rows = stmt.query(params![ticket_id, after_seq, limit])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(row_to_event(row)?);
        }
        Ok(out)
    }

    pub fn events_after(&self, after_id: i64, limit: i64) -> Result<Vec<TicketEvent>> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {EVENT_COLS} FROM ticket_events \
                 WHERE id > ?1 ORDER BY id ASC LIMIT ?2"
            ))
            .context("preparing event replay query")?;
        let mut rows = stmt.query(params![after_id, limit])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(row_to_event(row)?);
        }
        Ok(out)
    }

    pub fn latest_event_id(&self) -> Result<i64> {
        let conn = self.conn()?;
        conn.query_row(
            "SELECT COALESCE(MAX(id), 0) FROM ticket_events",
            [],
            |row| row.get(0),
        )
        .context("querying latest event id")
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_agent(
        &self,
        ticket_id: i64,
        parent_id: Option<i64>,
        role: AgentRole,
        task: &str,
        system_prompt: &str,
        model: &str,
        tools: &[String],
    ) -> Result<AgentRun> {
        let now = crate::now_secs();
        let tools_json = serde_json::to_string(tools).context("serializing agent tools")?;
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO agent_runs (ticket_id, parent_id, role, status, task, system_prompt, \
             model, tools_json, started_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
            params![
                ticket_id,
                parent_id,
                role.as_str(),
                AgentStatus::Starting.as_str(),
                task,
                system_prompt,
                model,
                tools_json,
                now
            ],
        )
        .context("inserting agent run")?;
        let id = conn.last_insert_rowid();
        fetch_agent(&conn, id)?.ok_or_else(|| anyhow!("agent {id} disappeared after insert"))
    }

    pub fn update_agent(&self, id: i64, status: AgentStatus, report: Option<Value>) -> Result<()> {
        let now = crate::now_secs();
        let report_json = match report {
            Some(value) => Some(serde_json::to_string(&value).context("serializing agent report")?),
            None => None,
        };
        let ended_at = if status.is_finished() {
            Some(now)
        } else {
            None
        };
        let conn = self.conn()?;
        conn.execute(
            "UPDATE agent_runs SET status = ?1, report_json = ?2, updated_at = ?3, \
             ended_at = COALESCE(?4, ended_at) WHERE id = ?5",
            params![status.as_str(), report_json, now, ended_at, id],
        )
        .context("updating agent run")?;
        Ok(())
    }

    pub fn get_agent(&self, id: i64) -> Result<Option<AgentRun>> {
        let conn = self.conn()?;
        fetch_agent(&conn, id)
    }

    pub fn list_agents(&self, ticket_id: i64) -> Result<Vec<AgentRun>> {
        let conn = self.conn()?;
        list_agents_with(&conn, ticket_id)
    }

    pub fn create_question(
        &self,
        ticket_id: i64,
        agent_id: Option<i64>,
        question: &str,
        options: &[String],
    ) -> Result<TicketQuestion> {
        let now = crate::now_secs();
        let options_json =
            serde_json::to_string(options).context("serializing question options")?;
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO questions (ticket_id, agent_id, question, options_json, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![ticket_id, agent_id, question, options_json, now],
        )
        .context("inserting question")?;
        let id = conn.last_insert_rowid();
        fetch_question(&conn, id)?.ok_or_else(|| anyhow!("question {id} disappeared after insert"))
    }

    pub fn answer_question(&self, id: i64, answer: &str) -> Result<Option<TicketQuestion>> {
        let now = crate::now_secs();
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare(&format!(
                "UPDATE questions SET answer = ?1, answered_at = ?2 WHERE id = ?3 \
                 RETURNING {QUESTION_COLS}"
            ))
            .context("preparing answer question statement")?;
        let mut rows = stmt.query(params![answer, now, id])?;
        match rows.next()? {
            Some(row) => Ok(Some(row_to_question(row)?)),
            None => Ok(None),
        }
    }

    pub fn get_question(&self, id: i64) -> Result<Option<TicketQuestion>> {
        let conn = self.conn()?;
        fetch_question(&conn, id)
    }

    pub fn list_questions(&self, ticket_id: i64) -> Result<Vec<TicketQuestion>> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {QUESTION_COLS} FROM questions WHERE ticket_id = ?1 ORDER BY id ASC"
            ))
            .context("preparing question list query")?;
        let mut rows = stmt.query([ticket_id])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(row_to_question(row)?);
        }
        Ok(out)
    }

    pub fn propose_followup(
        &self,
        ticket_id: i64,
        title: &str,
        body: &str,
        acceptance_criteria: Vec<AcceptanceCriterion>,
    ) -> Result<FollowupProposal> {
        let now = crate::now_secs();
        let ac_json = serde_json::to_string(&acceptance_criteria)
            .context("serializing followup acceptance criteria")?;
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO followup_proposals (ticket_id, title, body, acceptance_criteria_json, \
             status, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                ticket_id,
                title,
                body,
                ac_json,
                ProposalStatus::Proposed.as_str(),
                now
            ],
        )
        .context("inserting followup proposal")?;
        let id = conn.last_insert_rowid();
        fetch_followup(&conn, id)?.ok_or_else(|| anyhow!("followup {id} disappeared after insert"))
    }

    pub fn list_followups(&self, ticket_id: i64) -> Result<Vec<FollowupProposal>> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {FOLLOWUP_COLS} FROM followup_proposals \
                 WHERE ticket_id = ?1 ORDER BY id ASC"
            ))
            .context("preparing followup list query")?;
        let mut rows = stmt.query([ticket_id])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(row_to_followup(row)?);
        }
        Ok(out)
    }

    pub fn get_followup(&self, id: i64) -> Result<Option<FollowupProposal>> {
        let conn = self.conn()?;
        fetch_followup(&conn, id)
    }

    pub fn set_followup_status(&self, id: i64, status: ProposalStatus) -> Result<()> {
        let conn = self.conn()?;
        conn.execute(
            "UPDATE followup_proposals SET status = ?1 WHERE id = ?2",
            params![status.as_str(), id],
        )
        .context("updating followup status")?;
        Ok(())
    }

    pub fn propose_harness_change(
        &self,
        ticket_id: i64,
        summary: &str,
        files: &[String],
    ) -> Result<HarnessChangeProposal> {
        let now = crate::now_secs();
        let files_json = serde_json::to_string(files).context("serializing harness files")?;
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO harness_change_proposals (ticket_id, summary, files_json, status, \
             created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                ticket_id,
                summary,
                files_json,
                ProposalStatus::Proposed.as_str(),
                now
            ],
        )
        .context("inserting harness change proposal")?;
        let id = conn.last_insert_rowid();
        fetch_harness(&conn, id)?
            .ok_or_else(|| anyhow!("harness change {id} disappeared after insert"))
    }

    pub fn list_harness_changes(&self, ticket_id: i64) -> Result<Vec<HarnessChangeProposal>> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {HARNESS_COLS} FROM harness_change_proposals \
                 WHERE ticket_id = ?1 ORDER BY id ASC"
            ))
            .context("preparing harness change list query")?;
        let mut rows = stmt.query([ticket_id])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(row_to_harness(row)?);
        }
        Ok(out)
    }

    pub fn get_harness_change(&self, id: i64) -> Result<Option<HarnessChangeProposal>> {
        let conn = self.conn()?;
        fetch_harness(&conn, id)
    }

    pub fn set_harness_status(&self, id: i64, status: ProposalStatus) -> Result<()> {
        let conn = self.conn()?;
        conn.execute(
            "UPDATE harness_change_proposals SET status = ?1 WHERE id = ?2",
            params![status.as_str(), id],
        )
        .context("updating harness change status")?;
        Ok(())
    }

    pub fn ticket_view(&self, id: i64, event_limit: i64) -> Result<Option<TicketView>> {
        let conn = self.conn()?;
        let Some(ticket) = fetch_ticket(&conn, id)? else {
            return Ok(None);
        };
        let agents = list_agents_with(&conn, id)?;
        let events = recent_events(&conn, id, event_limit)?;
        let questions = list_questions_with(&conn, id)?;
        let followups = list_followups_with(&conn, id)?;
        let harness_changes = list_harness_with(&conn, id)?;
        Ok(Some(TicketView {
            ticket,
            agents,
            events,
            questions,
            followups,
            harness_changes,
        }))
    }

    pub fn board(&self) -> Result<BoardView> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {TICKET_COLS} FROM tickets ORDER BY updated_at DESC, id DESC"
            ))
            .context("preparing board query")?;
        let mut rows = stmt.query([])?;
        let mut tickets = Vec::new();
        while let Some(row) = rows.next()? {
            tickets.push(row_to_ticket(row)?);
        }
        drop(rows);
        drop(stmt);
        let event_id = conn.query_row(
            "SELECT COALESCE(MAX(id), 0) FROM ticket_events",
            [],
            |row| row.get(0),
        )?;
        Ok(BoardView { tickets, event_id })
    }
}

fn configure(conn: &mut Connection) -> Result<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;\
         PRAGMA synchronous = NORMAL;\
         PRAGMA busy_timeout = 5000;\
         PRAGMA foreign_keys = ON;",
    )
    .context("configuring sqlite pragmas")?;
    migrate(conn)
}

fn migrate(conn: &mut Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (version INTEGER PRIMARY KEY);",
    )
    .context("creating schema_migrations table")?;
    let current: Option<i64> = conn
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .context("reading schema version")?;
    let current = current.unwrap_or(0);
    if current < 1 {
        let tx = conn
            .transaction()
            .context("starting migration transaction")?;
        tx.execute_batch(SCHEMA_V1)
            .context("applying schema version 1")?;
        tx.execute("INSERT INTO schema_migrations (version) VALUES (1)", [])
            .context("recording schema version 1")?;
        tx.commit().context("committing migration")?;
    }
    if current < 2 {
        let tx = conn
            .transaction()
            .context("starting migration transaction")?;
        tx.execute_batch(SCHEMA_V2)
            .context("applying schema version 2")?;
        tx.execute("INSERT INTO schema_migrations (version) VALUES (2)", [])
            .context("recording schema version 2")?;
        tx.commit().context("committing migration")?;
    }
    Ok(())
}

fn claim_specific(
    conn: &Connection,
    id: i64,
    owner: &str,
    now: i64,
    lease_secs: i64,
) -> Result<Option<Ticket>> {
    let expires = now + lease_secs;
    let mut stmt = conn
        .prepare(&format!(
            "UPDATE tickets \
             SET status = 'working', phase = 'work', lease_owner = ?1, lease_expires = ?2, \
                 updated_at = ?3 \
             WHERE id = ?4 AND status = 'inbox' \
                 AND (lease_expires IS NULL OR lease_expires < ?3) \
             RETURNING {TICKET_COLS}"
        ))
        .context("preparing claim update")?;
    let mut rows = stmt.query(params![owner, expires, now, id])?;
    match rows.next()? {
        Some(row) => Ok(Some(row_to_ticket(row)?)),
        None => Ok(None),
    }
}

fn fetch_ticket(conn: &Connection, id: i64) -> Result<Option<Ticket>> {
    let mut stmt = conn
        .prepare(&format!("SELECT {TICKET_COLS} FROM tickets WHERE id = ?1"))
        .context("preparing ticket fetch")?;
    let mut rows = stmt.query([id])?;
    match rows.next()? {
        Some(row) => Ok(Some(row_to_ticket(row)?)),
        None => Ok(None),
    }
}

fn fetch_event(conn: &Connection, id: i64) -> Result<Option<TicketEvent>> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {EVENT_COLS} FROM ticket_events WHERE id = ?1"
        ))
        .context("preparing event fetch")?;
    let mut rows = stmt.query([id])?;
    match rows.next()? {
        Some(row) => Ok(Some(row_to_event(row)?)),
        None => Ok(None),
    }
}

fn fetch_agent(conn: &Connection, id: i64) -> Result<Option<AgentRun>> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {AGENT_COLS} FROM agent_runs WHERE id = ?1"
        ))
        .context("preparing agent fetch")?;
    let mut rows = stmt.query([id])?;
    match rows.next()? {
        Some(row) => Ok(Some(row_to_agent(row)?)),
        None => Ok(None),
    }
}

fn fetch_question(conn: &Connection, id: i64) -> Result<Option<TicketQuestion>> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {QUESTION_COLS} FROM questions WHERE id = ?1"
        ))
        .context("preparing question fetch")?;
    let mut rows = stmt.query([id])?;
    match rows.next()? {
        Some(row) => Ok(Some(row_to_question(row)?)),
        None => Ok(None),
    }
}

fn fetch_followup(conn: &Connection, id: i64) -> Result<Option<FollowupProposal>> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {FOLLOWUP_COLS} FROM followup_proposals WHERE id = ?1"
        ))
        .context("preparing followup fetch")?;
    let mut rows = stmt.query([id])?;
    match rows.next()? {
        Some(row) => Ok(Some(row_to_followup(row)?)),
        None => Ok(None),
    }
}

fn fetch_harness(conn: &Connection, id: i64) -> Result<Option<HarnessChangeProposal>> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {HARNESS_COLS} FROM harness_change_proposals WHERE id = ?1"
        ))
        .context("preparing harness change fetch")?;
    let mut rows = stmt.query([id])?;
    match rows.next()? {
        Some(row) => Ok(Some(row_to_harness(row)?)),
        None => Ok(None),
    }
}

fn list_agents_with(conn: &Connection, ticket_id: i64) -> Result<Vec<AgentRun>> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {AGENT_COLS} FROM agent_runs WHERE ticket_id = ?1 ORDER BY id DESC"
        ))
        .context("preparing agent list query")?;
    let mut rows = stmt.query([ticket_id])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(row_to_agent(row)?);
    }
    Ok(out)
}

fn list_questions_with(conn: &Connection, ticket_id: i64) -> Result<Vec<TicketQuestion>> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {QUESTION_COLS} FROM questions WHERE ticket_id = ?1 ORDER BY id ASC"
        ))
        .context("preparing question list query")?;
    let mut rows = stmt.query([ticket_id])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(row_to_question(row)?);
    }
    Ok(out)
}

fn list_followups_with(conn: &Connection, ticket_id: i64) -> Result<Vec<FollowupProposal>> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {FOLLOWUP_COLS} FROM followup_proposals \
             WHERE ticket_id = ?1 ORDER BY id ASC"
        ))
        .context("preparing followup list query")?;
    let mut rows = stmt.query([ticket_id])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(row_to_followup(row)?);
    }
    Ok(out)
}

fn list_harness_with(conn: &Connection, ticket_id: i64) -> Result<Vec<HarnessChangeProposal>> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {HARNESS_COLS} FROM harness_change_proposals \
             WHERE ticket_id = ?1 ORDER BY id ASC"
        ))
        .context("preparing harness change list query")?;
    let mut rows = stmt.query([ticket_id])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(row_to_harness(row)?);
    }
    Ok(out)
}

fn recent_events(conn: &Connection, ticket_id: i64, limit: i64) -> Result<Vec<TicketEvent>> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {EVENT_COLS} FROM ticket_events \
             WHERE ticket_id = ?1 ORDER BY seq DESC LIMIT ?2"
        ))
        .context("preparing recent events query")?;
    let mut rows = stmt.query(params![ticket_id, limit])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(row_to_event(row)?);
    }
    out.reverse();
    Ok(out)
}

fn parse_json_column<T: serde::de::DeserializeOwned>(raw: &str, what: &str) -> Result<T> {
    serde_json::from_str(raw).with_context(|| format!("parsing {what} JSON"))
}

fn row_to_ticket(row: &Row<'_>) -> Result<Ticket> {
    let status: String = row.get("status")?;
    let phase: String = row.get("phase")?;
    let priority: String = row.get("priority")?;
    let ac_json: String = row.get("acceptance_criteria_json")?;
    let labels_json: String = row.get("labels_json")?;
    Ok(Ticket {
        id: row.get("id")?,
        title: row.get("title")?,
        body: row.get("body")?,
        acceptance_criteria: parse_json_column(&ac_json, "acceptance criteria")?,
        status: TicketStatus::parse(&status)
            .with_context(|| format!("unknown ticket status {status:?}"))?,
        phase: TicketPhase::parse(&phase)
            .with_context(|| format!("unknown ticket phase {phase:?}"))?,
        priority: Priority::parse(&priority)
            .with_context(|| format!("unknown ticket priority {priority:?}"))?,
        labels: parse_json_column(&labels_json, "labels")?,
        worktree_path: row.get("worktree_path")?,
        lease_owner: row.get("lease_owner")?,
        lease_expires: row.get("lease_expires")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn row_to_event(row: &Row<'_>) -> Result<TicketEvent> {
    let kind: String = row.get("kind")?;
    let payload_json: String = row.get("payload_json")?;
    Ok(TicketEvent {
        id: row.get("id")?,
        ticket_id: row.get("ticket_id")?,
        agent_id: row.get("agent_id")?,
        seq: row.get("seq")?,
        kind: EventKind::parse(&kind).with_context(|| format!("unknown event kind {kind:?}"))?,
        payload: parse_json_column(&payload_json, "event payload")?,
        created_at: row.get("created_at")?,
    })
}

fn row_to_agent(row: &Row<'_>) -> Result<AgentRun> {
    let role: String = row.get("role")?;
    let status: String = row.get("status")?;
    let tools_json: String = row.get("tools_json")?;
    let report_json: Option<String> = row.get("report_json")?;
    let report = match report_json {
        Some(raw) => Some(parse_json_column(&raw, "agent report")?),
        None => None,
    };
    Ok(AgentRun {
        id: row.get("id")?,
        ticket_id: row.get("ticket_id")?,
        parent_id: row.get("parent_id")?,
        role: AgentRole::parse(&role).with_context(|| format!("unknown agent role {role:?}"))?,
        status: AgentStatus::parse(&status)
            .with_context(|| format!("unknown agent status {status:?}"))?,
        task: row.get("task")?,
        system_prompt: row.get("system_prompt")?,
        model: row.get("model")?,
        tools: parse_json_column(&tools_json, "agent tools")?,
        report,
        started_at: row.get("started_at")?,
        updated_at: row.get("updated_at")?,
        ended_at: row.get("ended_at")?,
    })
}

fn row_to_question(row: &Row<'_>) -> Result<TicketQuestion> {
    let options_json: String = row.get("options_json")?;
    Ok(TicketQuestion {
        id: row.get("id")?,
        ticket_id: row.get("ticket_id")?,
        agent_id: row.get("agent_id")?,
        question: row.get("question")?,
        options: parse_json_column(&options_json, "question options")?,
        answer: row.get("answer")?,
        created_at: row.get("created_at")?,
        answered_at: row.get("answered_at")?,
    })
}

fn row_to_followup(row: &Row<'_>) -> Result<FollowupProposal> {
    let ac_json: String = row.get("acceptance_criteria_json")?;
    let status: String = row.get("status")?;
    Ok(FollowupProposal {
        id: row.get("id")?,
        ticket_id: row.get("ticket_id")?,
        title: row.get("title")?,
        body: row.get("body")?,
        acceptance_criteria: parse_json_column(&ac_json, "followup acceptance criteria")?,
        status: ProposalStatus::parse(&status)
            .with_context(|| format!("unknown proposal status {status:?}"))?,
        created_at: row.get("created_at")?,
    })
}

fn row_to_harness(row: &Row<'_>) -> Result<HarnessChangeProposal> {
    let files_json: String = row.get("files_json")?;
    let status: String = row.get("status")?;
    Ok(HarnessChangeProposal {
        id: row.get("id")?,
        ticket_id: row.get("ticket_id")?,
        summary: row.get("summary")?,
        files: parse_json_column(&files_json, "harness files")?,
        status: ProposalStatus::parse(&status)
            .with_context(|| format!("unknown proposal status {status:?}"))?,
        created_at: row.get("created_at")?,
    })
}
