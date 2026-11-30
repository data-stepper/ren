//! Coordinator loop for one ticket.
//!
//! The coordinator owns ticket transitions. It can only talk to the human and
//! to subagents; it has no filesystem or shell tools.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, Result};
use ren_types::{
    AcceptanceCriterion, AgentRole, AgentStatus, EventKind, Ticket, TicketPhase, TicketStatus,
};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::agent::{AgentHandle, Runtime};
use crate::llm::{ChatMessage, ChatRequest, DeltaFn, ResetFn, ToolCall, ToolSchema};

pub fn spawn(runtime: Arc<Runtime>, ticket_id: i64) {
    tokio::spawn(async move {
        if let Err(error) = run(runtime.clone(), ticket_id).await {
            tracing::error!(ticket_id, %error, "coordinator failed");
            let _ = runtime.emit(
                ticket_id,
                None,
                EventKind::Error,
                json!({ "error": error.to_string() }),
            );
            if let Ok(Some(ticket)) = runtime.store.get_ticket(ticket_id) {
                if ticket.status == TicketStatus::Working {
                    let _ = runtime.store.update_status(
                        ticket_id,
                        TicketStatus::Blocked,
                        TicketPhase::Idle,
                    );
                    runtime.broadcast_board();
                }
            }
        }
    });
}

async fn run(runtime: Arc<Runtime>, ticket_id: i64) -> Result<()> {
    let _permit = runtime
        .permits
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| anyhow!("agent runtime is shutting down"))?;
    let ticket = runtime
        .store
        .get_ticket(ticket_id)?
        .ok_or_else(|| anyhow!("ticket {ticket_id} does not exist"))?;

    let tool_names: Vec<String> = TOOL_NAMES.iter().map(|name| name.to_string()).collect();
    let system_prompt = coordinator_prompt(&runtime, &ticket);
    let model = runtime.config.workflow.models.coordinator.clone();
    let agent = runtime.store.create_agent(
        ticket_id,
        None,
        AgentRole::Coordinator,
        "Own this ticket from working to done.",
        &system_prompt,
        &model,
        &tool_names,
    )?;
    let agent_id = agent.id;
    let status = Arc::new(Mutex::new(AgentStatus::Running));
    let cancel = CancellationToken::new();
    runtime.insert_agent(AgentHandle {
        agent_id,
        ticket_id,
        role: AgentRole::Coordinator,
        cancel: cancel.clone(),
        status: status.clone(),
    });
    let _ = runtime.emit(
        ticket_id,
        Some(agent_id),
        EventKind::AgentSpawned,
        json!({ "agent_id": agent_id, "role": "coordinator", "tools": tool_names }),
    );
    runtime.broadcast_ticket(ticket_id);

    let mut messages = vec![
        ChatMessage::system(system_prompt),
        ChatMessage::user(format!(
            "Ticket #{ticket_id}: {}\n\n{}\n\nAcceptance criteria:\n{}",
            ticket.title,
            ticket.body,
            serde_json::to_string_pretty(&ticket.acceptance_criteria).unwrap_or_default()
        )),
    ];
    let schemas = coordinator_schemas();
    let max_turns = runtime.config.workflow.limits.max_turns.max(20) * 2;
    let mut summary = String::new();

    let result: Result<String> = async {
        for _ in 0..max_turns {
            if cancel.is_cancelled() {
                return Err(anyhow!("coordinator cancelled"));
            }
            let rt = runtime.clone();
            let on_delta: DeltaFn = Arc::new(move |text: &str| {
                rt.delta(ticket_id, agent_id, text);
            });
            let reset_rt = runtime.clone();
            let on_reset: ResetFn = Arc::new(move || {
                reset_rt.delta_reset(ticket_id, agent_id);
            });
            let response = runtime
                .client
                .chat(
                    ChatRequest {
                        model: model.clone(),
                        messages: messages.clone(),
                        tools: schemas.clone(),
                        temperature: runtime.config.workflow.models.temperature,
                        on_reset: Some(on_reset),
                    },
                    Some(on_delta),
                )
                .await?;
            if !response.content.is_empty() {
                summary = response.content.clone();
                let _ = runtime.emit(
                    ticket_id,
                    Some(agent_id),
                    EventKind::AgentMessage,
                    json!({ "agent_id": agent_id, "content": response.content }),
                );
            }
            messages.push(ChatMessage::assistant(
                response.content,
                response.tool_calls.clone(),
            ));
            if response.tool_calls.is_empty() {
                return Ok(summary);
            }
            for call in response.tool_calls {
                let result = execute_tool(&runtime, ticket_id, agent_id, &call, &cancel).await;
                messages.push(ChatMessage::tool(call.id, result));
            }
        }
        Ok(summary)
    }
    .await;

    let (final_status, report) = match result {
        Ok(content) => {
            let report = json!({
                "status": "done",
                "role": "coordinator",
                "agent_id": agent_id,
                "summary": content,
            });
            (AgentStatus::Completed, report)
        }
        Err(error) => {
            let final_status = if cancel.is_cancelled() {
                AgentStatus::Killed
            } else {
                AgentStatus::Failed
            };
            let report = json!({
                "status": if final_status == AgentStatus::Killed { "killed" } else { "failed" },
                "role": "coordinator",
                "agent_id": agent_id,
                "error": format!("{error:#}"),
            });
            (final_status, report)
        }
    };
    *status.lock().unwrap() = final_status;
    let _ = runtime
        .store
        .update_agent(agent_id, final_status, Some(report.clone()));
    let _ = runtime.emit(
        ticket_id,
        Some(agent_id),
        EventKind::AgentStatus,
        json!({ "agent_id": agent_id, "status": final_status.as_str(), "report": report }),
    );
    if matches!(final_status, AgentStatus::Failed | AgentStatus::Killed) {
        if let Ok(Some(ticket)) = runtime.store.get_ticket(ticket_id) {
            if matches!(ticket.status, TicketStatus::Working | TicketStatus::Review) {
                let message = report
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("coordinator stopped");
                let _ = runtime.emit(
                    ticket_id,
                    Some(agent_id),
                    EventKind::Error,
                    json!({ "error": message }),
                );
                let _ = runtime.store.update_status(
                    ticket_id,
                    TicketStatus::Blocked,
                    TicketPhase::Idle,
                );
                let _ = runtime.emit(
                    ticket_id,
                    Some(agent_id),
                    EventKind::StatusChanged,
                    json!({
                        "status": "blocked",
                        "phase": "idle",
                        "reason": "coordinator stopped; see the error event"
                    }),
                );
                runtime.broadcast_board();
            }
        }
    }
    runtime.remove_agent(agent_id);
    runtime.active_tickets.lock().unwrap().remove(&ticket_id);
    runtime.broadcast_ticket(ticket_id);
    runtime.broadcast_board();
    Ok(())
}

fn coordinator_prompt(runtime: &Runtime, ticket: &Ticket) -> String {
    format!(
        r#"You are the ren coordinator for ticket #{id}.

You cannot edit files, read files, or run commands. You can only:
- talk to the human (ask_user, comment_ticket, edit_ticket_description)
- orchestrate subagents (spawn_subagent, list_subagents, subagent_status, subagent_context, kill_subagent)
- wait on timers (wait)
- move the ticket (move_ticket) and finish it (finish_ticket)
- propose followups and harness changes

The human-written acceptance criteria are immutable. They are the contract.

Workflow:
1. Decompose the work. Spawn worker subagents with the smallest explicit tool set.
2. Monitor them with wait/status/context. Kill stuck subagents.
3. When work seems complete, spawn an independent reviewer (role "reviewer", tools read/grep/glob/ls/bash).
4. If review fails, spawn more work. If it passes, move the ticket to review.
5. Run the mandatory retro: ask the human what would make the workflow faster, safer, smarter, or more accurate. Propose followups and harness changes.
6. Call finish_ticket only after the retro is complete.

Rules:
- Ask the human with ask_user for ambiguity or blockers. The ticket becomes blocked until answered.
- Use comment_ticket for progress.
- Subagents cannot spawn subagents and cannot talk to the human.
- Verify with fresh evidence, never with claims.
- Keep improving this harness during every retro.

Project coordinator guidance:
{guidance}"#,
        id = ticket.id,
        guidance = runtime.config.coordinator_md,
    )
}

const TOOL_NAMES: [&str; 13] = [
    "ask_user",
    "comment_ticket",
    "edit_ticket_description",
    "move_ticket",
    "spawn_subagent",
    "list_subagents",
    "subagent_status",
    "subagent_context",
    "kill_subagent",
    "wait",
    "propose_followup",
    "propose_harness_change",
    "finish_ticket",
];

fn schema(name: &str, description: &str, properties: Value, required: Vec<&str>) -> ToolSchema {
    ToolSchema {
        name: name.to_string(),
        description: description.to_string(),
        parameters: json!({
            "type": "object",
            "properties": properties,
            "required": required,
        }),
    }
}

fn coordinator_schemas() -> Vec<ToolSchema> {
    vec![
        schema(
            "ask_user",
            "Ask the human a question. Moves the ticket to blocked until answered.",
            json!({
                "question": { "type": "string" },
                "options": { "type": "array", "items": { "type": "string" } }
            }),
            vec!["question"],
        ),
        schema(
            "comment_ticket",
            "Post a progress comment visible on the ticket.",
            json!({ "text": { "type": "string" } }),
            vec!["text"],
        ),
        schema(
            "edit_ticket_description",
            "Edit the ticket description. Acceptance criteria cannot be changed.",
            json!({ "text": { "type": "string" } }),
            vec!["text"],
        ),
        schema(
            "move_ticket",
            "Move the ticket to working, review, blocked, or done.",
            json!({
                "status": { "type": "string", "enum": ["working", "review", "blocked", "done"] },
                "reason": { "type": "string" }
            }),
            vec!["status"],
        ),
        schema(
            "spawn_subagent",
            "Spawn a subagent with an explicit task, prompt, and tool allowlist.",
            json!({
                "task": { "type": "string" },
                "system_prompt": { "type": "string" },
                "tools": { "type": "array", "items": { "type": "string" } },
                "model": { "type": "string" },
                "role": { "type": "string", "enum": ["worker", "reviewer"] }
            }),
            vec!["task"],
        ),
        schema(
            "list_subagents",
            "List subagents for this ticket.",
            json!({}),
            vec![],
        ),
        schema(
            "subagent_status",
            "Get a subagent's status and latest report.",
            json!({ "agent_id": { "type": "integer" } }),
            vec!["agent_id"],
        ),
        schema(
            "subagent_context",
            "Read a bounded transcript of a subagent's activity.",
            json!({ "agent_id": { "type": "integer" } }),
            vec!["agent_id"],
        ),
        schema(
            "kill_subagent",
            "Cancel a stuck subagent.",
            json!({ "agent_id": { "type": "integer" } }),
            vec!["agent_id"],
        ),
        schema(
            "wait",
            "Wait 10-120 seconds, then get subagent status. Use while subagents work.",
            json!({ "seconds": { "type": "integer" } }),
            vec![],
        ),
        schema(
            "propose_followup",
            "Propose a followup ticket. The human can add it with one click.",
            json!({
                "title": { "type": "string" },
                "body": { "type": "string" },
                "criteria": { "type": "array", "items": { "type": "string" } }
            }),
            vec!["title", "body"],
        ),
        schema(
            "propose_harness_change",
            "Propose a change to the ren harness or workflow files for human approval.",
            json!({
                "summary": { "type": "string" },
                "files": { "type": "array", "items": { "type": "string" } }
            }),
            vec!["summary", "files"],
        ),
        schema(
            "finish_ticket",
            "Move a reviewed ticket to done. Only call after the retro is complete.",
            json!({}),
            vec![],
        ),
    ]
}

async fn execute_tool(
    runtime: &Arc<Runtime>,
    ticket_id: i64,
    agent_id: i64,
    call: &ToolCall,
    cancel: &CancellationToken,
) -> String {
    let args: Value = if call.arguments.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(&call.arguments)
            .unwrap_or_else(|error| json!({ "__parse_error": error.to_string() }))
    };
    let _ = runtime.emit(
        ticket_id,
        Some(agent_id),
        EventKind::ToolCall,
        json!({ "name": call.name, "tool_call_id": call.id, "arguments": crate::tools::truncate_result(call.arguments.clone(), 2000) }),
    );
    let result = match dispatch(runtime, ticket_id, agent_id, &call.name, &args, cancel).await {
        Ok(text) => text,
        Err(error) => format!("error: {error}"),
    };
    let result = crate::tools::truncate_result(result, 12_000);
    let _ = runtime.emit(
        ticket_id,
        Some(agent_id),
        EventKind::ToolResult,
        json!({ "name": call.name, "tool_call_id": call.id, "result": result }),
    );
    result
}

async fn dispatch(
    runtime: &Arc<Runtime>,
    ticket_id: i64,
    agent_id: i64,
    name: &str,
    args: &Value,
    cancel: &CancellationToken,
) -> Result<String> {
    match name {
        "ask_user" => ask_user(runtime, ticket_id, agent_id, args, cancel).await,
        "comment_ticket" => {
            let text = required_str(args, "text")?;
            runtime.emit(
                ticket_id,
                Some(agent_id),
                EventKind::Comment,
                json!({ "text": text, "agent_id": agent_id }),
            )?;
            runtime.broadcast_ticket(ticket_id);
            Ok("comment posted".to_string())
        }
        "edit_ticket_description" => {
            let text = required_str(args, "text")?;
            runtime.store.update_description(ticket_id, text)?;
            runtime.emit(
                ticket_id,
                Some(agent_id),
                EventKind::DescriptionEdited,
                json!({ "text": text }),
            )?;
            runtime.broadcast_ticket(ticket_id);
            Ok("description updated".to_string())
        }
        "move_ticket" => {
            let status = required_str(args, "status")?;
            let target = TicketStatus::parse(status)
                .ok_or_else(|| anyhow!("unknown ticket status `{status}`"))?;
            move_ticket(runtime, ticket_id, agent_id, target, args)?;
            Ok(format!("ticket moved to {}", target.as_str()))
        }
        "spawn_subagent" => {
            let task = required_str(args, "task")?.to_string();
            let system_prompt = optional_str(args, "system_prompt").map(str::to_string);
            let model = optional_str(args, "model").map(str::to_string);
            let role = match optional_str(args, "role") {
                Some("reviewer") => AgentRole::Reviewer,
                _ => AgentRole::Worker,
            };
            let tools = args
                .get("tools")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let id = crate::agent::subagent::spawn(
                runtime.clone(),
                ticket_id,
                Some(agent_id),
                role,
                task,
                system_prompt,
                tools,
                model,
            )?;
            Ok(json!({ "agent_id": id }).to_string())
        }
        "list_subagents" => {
            let agents = runtime.store.list_agents(ticket_id)?;
            Ok(serde_json::to_string_pretty(&agents)?)
        }
        "subagent_status" => {
            let id = required_i64(args, "agent_id")?;
            let run = runtime.store.get_agent(id)?;
            let live = runtime.agent_status(id);
            Ok(json!({ "agent": run, "live_status": live.map(|s| s.as_str()) }).to_string())
        }
        "subagent_context" => {
            let id = required_i64(args, "agent_id")?;
            let events = runtime.store.list_events(ticket_id, 0, 2_000)?;
            let mut out = String::new();
            for event in events.into_iter().filter(|e| e.agent_id == Some(id)) {
                out.push_str(&format!(
                    "[{}] {}: {}\n",
                    event.seq,
                    event.kind.as_str(),
                    event.payload
                ));
            }
            if out.is_empty() {
                out.push_str("(no activity yet)");
            }
            Ok(crate::tools::truncate_result(out, 10_000))
        }
        "kill_subagent" => {
            let id = required_i64(args, "agent_id")?;
            if let Some(handle) = runtime.agents.lock().unwrap().get(&id) {
                handle.cancel.cancel();
            }
            runtime.store.update_agent(
                id,
                AgentStatus::Killed,
                Some(json!({ "status": "killed", "by": "coordinator" })),
            )?;
            runtime.emit(
                ticket_id,
                Some(agent_id),
                EventKind::AgentKilled,
                json!({ "agent_id": id }),
            )?;
            runtime.broadcast_ticket(ticket_id);
            Ok(format!("subagent {id} killed"))
        }
        "wait" => {
            let limits = &runtime.config.workflow.limits;
            let seconds = optional_i64(args, "seconds")
                .unwrap_or(limits.default_timer_secs as i64)
                .clamp(1, limits.max_timer_secs as i64);
            runtime.emit(
                ticket_id,
                Some(agent_id),
                EventKind::TimerSet,
                json!({ "seconds": seconds }),
            )?;
            tokio::select! {
                _ = cancel.cancelled() => return Err(anyhow!("coordinator cancelled")),
                _ = tokio::time::sleep(Duration::from_secs(seconds as u64)) => {}
            }
            let agents = runtime.store.list_agents(ticket_id)?;
            Ok(serde_json::to_string_pretty(&agents)?)
        }
        "propose_followup" => {
            let title = required_str(args, "title")?;
            let body = required_str(args, "body")?;
            let mut criteria = Vec::new();
            if let Some(items) = args.get("criteria").and_then(Value::as_array) {
                for (index, item) in items.iter().enumerate() {
                    if let Some(text) = item.as_str() {
                        criteria.push(AcceptanceCriterion::new(format!("AC{}", index + 1), text));
                    }
                }
            }
            let proposal = runtime
                .store
                .propose_followup(ticket_id, title, body, criteria)?;
            runtime.emit(
                ticket_id,
                Some(agent_id),
                EventKind::FollowupProposed,
                json!({ "proposal_id": proposal.id, "title": proposal.title }),
            )?;
            runtime.broadcast_ticket(ticket_id);
            Ok(json!({ "proposal_id": proposal.id }).to_string())
        }
        "propose_harness_change" => {
            let summary = required_str(args, "summary")?;
            let files = args
                .get("files")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let proposal = runtime
                .store
                .propose_harness_change(ticket_id, summary, &files)?;
            runtime.emit(
                ticket_id,
                Some(agent_id),
                EventKind::HarnessChangeProposed,
                json!({ "proposal_id": proposal.id, "summary": proposal.summary, "files": proposal.files }),
            )?;
            runtime.broadcast_ticket(ticket_id);
            Ok(json!({ "proposal_id": proposal.id }).to_string())
        }
        "finish_ticket" => {
            let ticket = runtime
                .store
                .get_ticket(ticket_id)?
                .ok_or_else(|| anyhow!("ticket missing"))?;
            if ticket.status != TicketStatus::Review && ticket.status != TicketStatus::Done {
                return Err(anyhow!(
                    "ticket must be in review before finish_ticket (currently {})",
                    ticket.status.as_str()
                ));
            }
            let events = runtime.store.list_events(ticket_id, 0, 5_000)?;
            let asked = events
                .iter()
                .any(|event| event.kind == EventKind::RetroQuestion);
            let answered = events
                .iter()
                .any(|event| event.kind == EventKind::RetroAnswer);
            if !asked || !answered {
                return Err(anyhow!(
                    "the blocking retro is mandatory: ask the human with ask_user and wait for an answer before finish_ticket"
                ));
            }
            runtime
                .store
                .update_status(ticket_id, TicketStatus::Done, TicketPhase::Idle)?;
            runtime.emit(
                ticket_id,
                Some(agent_id),
                EventKind::StatusChanged,
                json!({ "status": "done", "phase": "idle", "reason": "coordinator finished" }),
            )?;
            runtime.broadcast_board();
            runtime.broadcast_ticket(ticket_id);
            Ok("ticket is done".to_string())
        }
        other => Err(anyhow!("unknown coordinator tool `{other}`")),
    }
}

async fn ask_user(
    runtime: &Arc<Runtime>,
    ticket_id: i64,
    agent_id: i64,
    args: &Value,
    cancel: &CancellationToken,
) -> Result<String> {
    let question = required_str(args, "question")?.to_string();
    let options: Vec<String> = args
        .get("options")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let created = runtime
        .store
        .create_question(ticket_id, Some(agent_id), &question, &options)?;
    let receiver = runtime.register_waiter(created.id);
    let current_phase = runtime
        .store
        .get_ticket(ticket_id)?
        .map(|ticket| ticket.phase)
        .unwrap_or(TicketPhase::Work);
    runtime
        .store
        .update_status(ticket_id, TicketStatus::Blocked, current_phase)?;
    runtime.emit(
        ticket_id,
        Some(agent_id),
        EventKind::RetroQuestion,
        json!({
            "question_id": created.id,
            "question": created.question,
            "options": created.options
        }),
    )?;
    runtime.emit(
        ticket_id,
        Some(agent_id),
        EventKind::StatusChanged,
        json!({ "status": "blocked", "phase": current_phase.as_str(), "reason": "waiting for human" }),
    )?;
    runtime.broadcast_board();
    runtime.broadcast_ticket(ticket_id);

    tokio::select! {
        _ = cancel.cancelled() => Err(anyhow!("coordinator cancelled while waiting for human")),
        result = tokio::time::timeout(Duration::from_secs(3_600), receiver) => {
            match result {
                Ok(Ok(answer)) => Ok(format!("human answered: {answer}")),
                _ => Ok("no answer yet; the ticket remains blocked".to_string()),
            }
        }
    }
}

fn move_ticket(
    runtime: &Arc<Runtime>,
    ticket_id: i64,
    agent_id: i64,
    target: TicketStatus,
    args: &Value,
) -> Result<()> {
    let ticket = runtime
        .store
        .get_ticket(ticket_id)?
        .ok_or_else(|| anyhow!("ticket {ticket_id} does not exist"))?;
    let from = ticket.status;
    if from == target {
        return Ok(());
    }
    if !transition_allowed(from, target) {
        return Err(anyhow!(
            "illegal transition {} -> {}",
            from.as_str(),
            target.as_str()
        ));
    }
    let phase = match target {
        TicketStatus::Inbox => TicketPhase::Idle,
        TicketStatus::Working => TicketPhase::Work,
        TicketStatus::Review => TicketPhase::Verify,
        TicketStatus::Done => TicketPhase::Idle,
        TicketStatus::Blocked => TicketPhase::Idle,
    };
    runtime.store.update_status(ticket_id, target, phase)?;
    let reason = optional_str(args, "reason").unwrap_or("");
    runtime.emit(
        ticket_id,
        Some(agent_id),
        EventKind::StatusChanged,
        json!({ "status": target.as_str(), "phase": phase.as_str(), "reason": reason }),
    )?;
    runtime.broadcast_board();
    runtime.broadcast_ticket(ticket_id);
    Ok(())
}

fn transition_allowed(from: TicketStatus, to: TicketStatus) -> bool {
    use TicketStatus::*;
    matches!(
        (from, to),
        (Inbox, Working)
            | (Inbox, Blocked)
            | (Working, Review)
            | (Working, Blocked)
            | (Review, Working)
            | (Review, Done)
            | (Review, Blocked)
            | (Blocked, Working)
            | (Blocked, Review)
            | (Blocked, Done)
    )
}

fn required_str<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| anyhow!("missing required string `{key}`"))
}

fn optional_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn required_i64(args: &Value, key: &str) -> Result<i64> {
    args.get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| anyhow!("missing required integer `{key}`"))
}

fn optional_i64(args: &Value, key: &str) -> Option<i64> {
    args.get(key).and_then(Value::as_i64)
}
