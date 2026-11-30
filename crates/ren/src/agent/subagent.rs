//! Subagent loop: one delegated task, an explicit tool set, a structured report.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, Result};
use futures_util::future::join_all;
use ren_types::{AgentRole, AgentStatus, EventKind};
use serde_json::{json, Value};
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;

use crate::agent::{AgentHandle, Runtime};
use crate::llm::{ChatMessage, ChatRequest, DeltaFn, ResetFn, ToolCall};
use crate::tools::{ChangeBudget, Scope, ToolContext};

const WORKER_PROMPT: &str = r#"You are a worker subagent inside ren. You cannot ask the human and you cannot spawn subagents.
Use only the tools you were given. Work in the ticket's workspace.
When done, reply with a concise report:
- status: done | failed
- summary of what you did
- files changed
- commands run and their outcome
- evidence that the task is complete
- remaining risks or blockers
Do not edit acceptance criteria. Do not invent results."#;

const REVIEWER_PROMPT: &str = r#"You are an independent reviewer subagent inside ren. You cannot ask the human and you cannot spawn subagents.
You must not edit files. Use read/grep/glob/ls and bash (to run checks/tests) to verify every acceptance criterion from fresh evidence.
Return a JSON object only, in this shape:
{"status":"done|failed","summary":"...","criteria":[{"id":"AC1","text":"...","pass":true,"evidence":"..."}],"blockers":["..."]}
A criterion passes only when fresh evidence proves it. Do not trust claims from other agents."#;

fn default_prompt(role: AgentRole) -> &'static str {
    match role {
        AgentRole::Reviewer => REVIEWER_PROMPT,
        _ => WORKER_PROMPT,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn spawn(
    runtime: Arc<Runtime>,
    ticket_id: i64,
    parent_id: Option<i64>,
    role: AgentRole,
    task: String,
    system_prompt: Option<String>,
    tools: Vec<String>,
    model: Option<String>,
) -> Result<i64> {
    let model = model.unwrap_or_else(|| match role {
        AgentRole::Reviewer => runtime.config.workflow.models.reviewer.clone(),
        _ => runtime.config.workflow.models.subagent.clone(),
    });
    let system_prompt = system_prompt.unwrap_or_else(|| default_prompt(role).to_string());
    let mut allowed = tools;
    if allowed.is_empty() {
        allowed = if role == AgentRole::Reviewer {
            vec![
                "read".to_string(),
                "grep".to_string(),
                "glob".to_string(),
                "ls".to_string(),
                "bash".to_string(),
            ]
        } else {
            runtime.tools.names()
        };
    }
    allowed.retain(|name| runtime.tools.contains(name));

    let run = runtime.store.create_agent(
        ticket_id,
        parent_id,
        role,
        &task,
        &system_prompt,
        &model,
        &allowed,
    )?;
    runtime.emit(
        ticket_id,
        Some(run.id),
        EventKind::AgentSpawned,
        json!({
            "agent_id": run.id,
            "role": role.as_str(),
            "task": task,
            "tools": allowed,
            "model": model,
        }),
    )?;

    let status = Arc::new(Mutex::new(AgentStatus::Starting));
    let cancel = CancellationToken::new();
    runtime.insert_agent(AgentHandle {
        agent_id: run.id,
        ticket_id,
        role,
        cancel: cancel.clone(),
        status: status.clone(),
    });
    runtime.broadcast_ticket(ticket_id);

    let agent_id = run.id;
    tokio::spawn(async move {
        run_agent(
            runtime,
            ticket_id,
            agent_id,
            role,
            task,
            system_prompt,
            allowed,
            model,
            cancel,
            status,
        )
        .await;
    });
    Ok(agent_id)
}

#[allow(clippy::too_many_arguments)]
async fn run_agent(
    runtime: Arc<Runtime>,
    ticket_id: i64,
    agent_id: i64,
    role: AgentRole,
    task: String,
    system_prompt: String,
    allowed: Vec<String>,
    model: String,
    cancel: CancellationToken,
    status: Arc<Mutex<AgentStatus>>,
) {
    *status.lock().unwrap() = AgentStatus::Running;
    let _ = runtime
        .store
        .update_agent(agent_id, AgentStatus::Running, None);
    let _ = runtime.emit(
        ticket_id,
        Some(agent_id),
        EventKind::AgentStatus,
        json!({ "agent_id": agent_id, "status": "running" }),
    );
    runtime.broadcast_ticket(ticket_id);

    let max_seconds = runtime.config.workflow.limits.max_subagent_seconds.max(30);
    let outcome = tokio::select! {
        _ = cancel.cancelled() => Err(anyhow!("subagent cancelled")),
        result = tokio::time::timeout(
            Duration::from_secs(max_seconds),
            run_loop(
                runtime.clone(),
                ticket_id,
                agent_id,
                role,
                task,
                system_prompt,
                allowed,
                model,
            ),
        ) => match result {
            Ok(inner) => inner,
            Err(_) => Err(anyhow!("subagent exceeded {max_seconds}s time limit")),
        },
    };

    let (final_status, report) = match outcome {
        Ok(content) => {
            let report = json!({
                "status": "done",
                "role": role.as_str(),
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
                "role": role.as_str(),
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
        if final_status == AgentStatus::Killed {
            EventKind::AgentKilled
        } else {
            EventKind::AgentStatus
        },
        json!({ "agent_id": agent_id, "status": final_status.as_str(), "report": report }),
    );
    runtime.remove_agent(agent_id);
    runtime.broadcast_ticket(ticket_id);
}

#[allow(clippy::too_many_arguments)]
async fn run_loop(
    runtime: Arc<Runtime>,
    ticket_id: i64,
    agent_id: i64,
    role: AgentRole,
    task: String,
    system_prompt: String,
    allowed: Vec<String>,
    model: String,
) -> Result<String> {
    let ticket = runtime
        .store
        .get_ticket(ticket_id)?
        .ok_or_else(|| anyhow!("ticket {ticket_id} disappeared"))?;
    let root = ticket
        .worktree_path
        .as_ref()
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| runtime.config.root.clone());
    let scope = if role == AgentRole::Reviewer {
        Scope::read_only(root.clone())
    } else {
        Scope::new(root.clone())
    };
    let budget = ChangeBudget::new(runtime.config.workflow.limits.max_changed_lines);
    let ctx = ToolContext {
        root,
        ticket_id: Some(ticket_id),
        agent_id: Some(agent_id),
        scope: Some(Arc::new(scope)),
        budget: Some(Arc::new(budget)),
        max_result_chars: runtime.config.workflow.limits.tool_result_max_chars,
        bash_timeout_s: runtime.config.workflow.limits.bash_timeout_s,
        bash_allow: runtime.config.workflow.bash.allow.clone(),
        criteria: ticket.acceptance_criteria.clone(),
    };

    let schemas = runtime.tools.schemas(&allowed);
    let mut messages = vec![ChatMessage::system(system_prompt), ChatMessage::user(task)];
    let max_turns = runtime.config.workflow.limits.max_turns.max(1);
    let mut last_content = String::new();

    for _ in 0..max_turns {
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
            last_content = response.content.clone();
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
            return Ok(last_content);
        }
        let results = execute_calls(
            &runtime,
            &ctx,
            response.tool_calls.clone(),
            agent_id,
            ticket_id,
        )
        .await;
        for (call, result) in response.tool_calls.iter().zip(results) {
            messages.push(ChatMessage::tool(call.id.clone(), result));
        }
    }
    Ok(format!("{last_content}\n(stopped: max turns reached)"))
}

async fn execute_calls(
    runtime: &Arc<Runtime>,
    ctx: &ToolContext,
    calls: Vec<ToolCall>,
    agent_id: i64,
    ticket_id: i64,
) -> Vec<String> {
    let mut resource_locks: HashMap<String, Arc<AsyncMutex<()>>> = HashMap::new();
    let mut futures = Vec::with_capacity(calls.len());
    for (index, call) in calls.into_iter().enumerate() {
        let args: Value = if call.arguments.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(&call.arguments)
                .unwrap_or_else(|error| json!({ "__parse_error": error.to_string() }))
        };
        let tool = runtime.tools.get(&call.name);
        let resource = tool.as_ref().and_then(|tool| tool.resource(&args));
        let lock = resource.map(|resource| {
            resource_locks
                .entry(resource)
                .or_insert_with(|| Arc::new(AsyncMutex::new(())))
                .clone()
        });
        let rt = runtime.clone();
        let ctx = ctx.clone();
        let name = call.name.clone();
        let call_id = if call.id.is_empty() {
            format!("call_{index}")
        } else {
            call.id.clone()
        };
        let _ = rt.emit(
            ticket_id,
            Some(agent_id),
            EventKind::ToolCall,
            json!({ "name": name, "tool_call_id": call_id, "arguments": crate::tools::truncate_result(call.arguments.clone(), 2000) }),
        );
        futures.push(async move {
            let result = match tool {
                None => format!("error: unknown tool `{name}`"),
                Some(tool) => {
                    let _guard = match lock {
                        Some(lock) => Some(lock.lock_owned().await),
                        None => None,
                    };
                    match tool.execute(args, &ctx).await {
                        Ok(text) => text,
                        Err(error) => format!("error: {error}"),
                    }
                }
            };
            let result = crate::tools::truncate_result(result, ctx.max_result_chars);
            let _ = rt.emit(
                ticket_id,
                Some(agent_id),
                EventKind::ToolResult,
                json!({ "name": name, "tool_call_id": call_id, "result": result }),
            );
            result
        });
    }
    join_all(futures).await
}
