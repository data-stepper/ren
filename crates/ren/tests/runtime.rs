use std::sync::Arc;
use std::time::Duration;

use ren::agent::Runtime;
use ren::config;
use ren::llm::{ChatResponse, ScriptedClient, ToolCall};
use ren::store::Store;
use ren_types::{AcceptanceCriterion, AgentStatus, EventKind, TicketStatus};
use tokio::sync::broadcast;

fn tool_call(id: &str, name: &str, arguments: &str) -> ToolCall {
    ToolCall {
        id: id.to_string(),
        name: name.to_string(),
        arguments: arguments.to_string(),
    }
}

#[tokio::test]
async fn coordinator_moves_a_ticket_to_done() {
    let dir = tempfile::tempdir().unwrap();
    let config = Arc::new(config::load(dir.path()).unwrap());
    let store = Arc::new(Store::open(&config.db_path).unwrap());
    let ticket = store
        .create_ticket(
            "ticket",
            "body",
            vec![AcceptanceCriterion::new("AC1", "it works")],
        )
        .unwrap();
    let client = Arc::new(ScriptedClient::new(vec![
        ChatResponse {
            content: String::new(),
            tool_calls: vec![tool_call("1", "move_ticket", "{\"status\":\"review\"}")],
            usage: None,
        },
        ChatResponse {
            content: String::new(),
            tool_calls: vec![tool_call(
                "2",
                "ask_user",
                "{\"question\":\"How can ren improve?\",\"options\":[\"faster\",\"safer\"]}",
            )],
            usage: None,
        },
        ChatResponse {
            content: String::new(),
            tool_calls: vec![tool_call("3", "finish_ticket", "{}")],
            usage: None,
        },
        ChatResponse {
            content: "all done".to_string(),
            tool_calls: Vec::new(),
            usage: None,
        },
    ]));
    let (events, _) = broadcast::channel(64);
    let runtime = Runtime::new(store.clone(), config, client, events).await;
    runtime.start_ticket(ticket.id).await.unwrap();

    let mut answered = false;
    for _ in 0..120 {
        tokio::time::sleep(Duration::from_millis(25)).await;
        let questions = store.list_questions(ticket.id).unwrap();
        if let Some(question) = questions.iter().find(|question| question.answer.is_none()) {
            runtime
                .answer_question(ticket.id, question.id, "faster".to_string())
                .unwrap();
            answered = true;
            break;
        }
    }
    assert!(answered, "coordinator never asked the retro question");

    let mut reached_done = false;
    for _ in 0..120 {
        tokio::time::sleep(Duration::from_millis(25)).await;
        let current = store.get_ticket(ticket.id).unwrap().unwrap();
        if current.status == TicketStatus::Done {
            reached_done = true;
            break;
        }
    }
    assert!(reached_done, "ticket never reached done");

    let agents = store.list_agents(ticket.id).unwrap();
    assert_eq!(agents[0].status, AgentStatus::Completed);
    let events = store.list_events(ticket.id, 0, 100).unwrap();
    assert!(events.iter().any(|event| {
        event.kind == EventKind::StatusChanged && event.payload["status"] == "done"
    }));
}

#[tokio::test]
async fn coordinator_failure_blocks_the_ticket() {
    let dir = tempfile::tempdir().unwrap();
    let config = Arc::new(config::load(dir.path()).unwrap());
    let store = Arc::new(Store::open(&config.db_path).unwrap());
    let ticket = store
        .create_ticket(
            "ticket",
            "body",
            vec![AcceptanceCriterion::new("AC1", "it works")],
        )
        .unwrap();
    let client = Arc::new(ScriptedClient::new(Vec::new()));
    let (events, _) = broadcast::channel(64);
    let runtime = Runtime::new(store.clone(), config, client, events).await;
    runtime.start_ticket(ticket.id).await.unwrap();

    let mut blocked = false;
    for _ in 0..120 {
        tokio::time::sleep(Duration::from_millis(25)).await;
        if store.get_ticket(ticket.id).unwrap().unwrap().status == TicketStatus::Blocked {
            blocked = true;
            break;
        }
    }
    assert!(blocked, "ticket never became blocked");
    let agents = store.list_agents(ticket.id).unwrap();
    assert_eq!(agents[0].status, AgentStatus::Failed);
    let events = store.list_events(ticket.id, 0, 100).unwrap();
    assert!(events.iter().any(|event| event.kind == EventKind::Error));
}
