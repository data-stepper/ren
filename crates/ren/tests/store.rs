use ren::store::Store;
use ren_types::*;
use serde_json::json;

fn ac(id: &str, text: &str) -> AcceptanceCriterion {
    AcceptanceCriterion::new(id, text)
}

#[test]
fn create_list_get_ticket() {
    let store = Store::in_memory().unwrap();
    let criteria = vec![ac("ac1", "works"), ac("ac2", "is fast")];
    let ticket = store
        .create_ticket("First", "body text", criteria.clone())
        .unwrap();

    assert_eq!(ticket.status, TicketStatus::Inbox);
    assert_eq!(ticket.phase, TicketPhase::Idle);
    assert_eq!(ticket.acceptance_criteria, criteria);
    assert_eq!(ticket.worktree_path, None);
    assert_eq!(ticket.lease_owner, None);
    assert_eq!(ticket.lease_expires, None);

    let fetched = store.get_ticket(ticket.id).unwrap().unwrap();
    assert_eq!(fetched, ticket);
    assert!(store.get_ticket(ticket.id + 999).unwrap().is_none());

    let all = store.list_tickets().unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0], ticket);

    let updated = store
        .update_status(ticket.id, TicketStatus::Review, TicketPhase::Verify)
        .unwrap();
    assert_eq!(updated.status, TicketStatus::Review);
    assert_eq!(updated.phase, TicketPhase::Verify);

    let rephased = store.set_phase(ticket.id, TicketPhase::Retro).unwrap();
    assert_eq!(rephased.phase, TicketPhase::Retro);

    let described = store.update_description(ticket.id, "new body").unwrap();
    assert_eq!(described.body, "new body");
    assert_eq!(store.get_ticket(ticket.id).unwrap().unwrap(), described);
}

#[test]
fn claim_is_atomic_and_oldest_first() {
    let store = Store::in_memory().unwrap();
    let first = store.create_ticket("first", "", vec![]).unwrap();
    let second = store.create_ticket("second", "", vec![]).unwrap();

    let claimed = store.claim_ticket("owner-a", 60).unwrap().unwrap();
    assert_eq!(claimed.id, first.id);
    assert_eq!(claimed.status, TicketStatus::Working);
    assert_eq!(claimed.phase, TicketPhase::Work);
    assert_eq!(claimed.lease_owner.as_deref(), Some("owner-a"));
    assert!(claimed.lease_expires.is_some());

    // The first ticket is no longer claimable, so this must return the second.
    let next = store.claim_ticket("owner-b", 60).unwrap().unwrap();
    assert_eq!(next.id, second.id);

    // Nothing left in the inbox.
    assert!(store.claim_ticket("owner-c", 60).unwrap().is_none());
}

#[test]
fn claim_ticket_id_targets_specific_ticket() {
    let store = Store::in_memory().unwrap();
    let first = store.create_ticket("first", "", vec![]).unwrap();
    let second = store.create_ticket("second", "", vec![]).unwrap();

    let claimed = store
        .claim_ticket_id(second.id, "owner", 60)
        .unwrap()
        .unwrap();
    assert_eq!(claimed.id, second.id);
    assert_eq!(claimed.status, TicketStatus::Working);

    // Already claimed, and the oldest-first claim skips it for the first ticket.
    assert!(store
        .claim_ticket_id(second.id, "other", 60)
        .unwrap()
        .is_none());
    let remaining = store.claim_ticket("owner", 60).unwrap().unwrap();
    assert_eq!(remaining.id, first.id);

    assert!(store
        .claim_ticket_id(12_345, "owner", 60)
        .unwrap()
        .is_none());
}

#[test]
fn requeue_expired_returns_expired_working_tickets() {
    let store = Store::in_memory().unwrap();
    let ticket = store.create_ticket("t", "", vec![]).unwrap();
    let claimed = store.claim_ticket("owner", 1).unwrap().unwrap();
    assert_eq!(claimed.id, ticket.id);

    assert!(store.requeue_expired(0).unwrap().is_empty());

    let requeued = store.requeue_expired(ren::now_secs() + 10).unwrap();
    assert_eq!(requeued, vec![ticket.id]);

    let ticket = store.get_ticket(ticket.id).unwrap().unwrap();
    assert_eq!(ticket.status, TicketStatus::Inbox);
    assert_eq!(ticket.phase, TicketPhase::Idle);
    assert_eq!(ticket.lease_owner, None);
    assert_eq!(ticket.lease_expires, None);

    // Idempotent: nothing remains to requeue.
    assert!(store.requeue_expired(i64::MAX).unwrap().is_empty());
}

#[test]
fn append_event_assigns_incrementing_seq() {
    let store = Store::in_memory().unwrap();
    let ticket = store.create_ticket("t", "", vec![]).unwrap();
    let other = store.create_ticket("other", "", vec![]).unwrap();

    let first = store
        .append_event(ticket.id, None, EventKind::TicketCreated, json!({ "n": 1 }))
        .unwrap();
    let second = store
        .append_event(
            ticket.id,
            Some(7),
            EventKind::Comment,
            json!({ "text": "hi" }),
        )
        .unwrap();
    let third = store
        .append_event(other.id, None, EventKind::Comment, json!({ "text": "x" }))
        .unwrap();

    assert_eq!(first.seq, 1);
    assert_eq!(second.seq, 2);
    assert_eq!(second.agent_id, Some(7));
    assert_eq!(second.payload, json!({ "text": "hi" }));
    assert!(second.id > first.id);
    assert_eq!(third.seq, 1);

    let all = store.list_events(ticket.id, 0, 100).unwrap();
    assert_eq!(all.iter().map(|e| e.seq).collect::<Vec<_>>(), vec![1, 2]);

    let after = store.list_events(ticket.id, 1, 100).unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].seq, 2);
    assert_eq!(after[0].id, second.id);

    let replay = store.events_after(first.id, 100).unwrap();
    assert_eq!(
        replay.iter().map(|e| e.id).collect::<Vec<_>>(),
        vec![second.id, third.id]
    );

    assert_eq!(store.latest_event_id().unwrap(), third.id);
}

#[test]
fn questions_can_be_created_and_answered() {
    let store = Store::in_memory().unwrap();
    let ticket = store.create_ticket("t", "", vec![]).unwrap();
    let options = vec!["yes".to_string(), "no".to_string()];

    let question = store
        .create_question(ticket.id, Some(3), "Ship it?", &options)
        .unwrap();
    assert_eq!(question.question, "Ship it?");
    assert_eq!(question.options, options);
    assert_eq!(question.answer, None);
    assert_eq!(question.answered_at, None);

    let answered = store.answer_question(question.id, "yes").unwrap().unwrap();
    assert_eq!(answered.answer.as_deref(), Some("yes"));
    assert!(answered.answered_at.is_some());
    assert_eq!(store.get_question(question.id).unwrap().unwrap(), answered);

    let listed = store.list_questions(ticket.id).unwrap();
    assert_eq!(listed, vec![answered]);

    assert!(store
        .answer_question(question.id + 999, "nope")
        .unwrap()
        .is_none());
}

#[test]
fn followup_and_harness_proposals_lifecycle() {
    let store = Store::in_memory().unwrap();
    let ticket = store.create_ticket("t", "", vec![]).unwrap();
    let criteria = vec![ac("ac1", "done")];

    let followup = store
        .propose_followup(ticket.id, "Next", "do more", criteria.clone())
        .unwrap();
    assert_eq!(followup.status, ProposalStatus::Proposed);
    assert_eq!(followup.acceptance_criteria, criteria);
    assert_eq!(store.get_followup(followup.id).unwrap().unwrap(), followup);
    assert_eq!(
        store.list_followups(ticket.id).unwrap(),
        vec![followup.clone()]
    );

    store
        .set_followup_status(followup.id, ProposalStatus::Approved)
        .unwrap();
    assert_eq!(
        store.get_followup(followup.id).unwrap().unwrap().status,
        ProposalStatus::Approved
    );

    let files = vec!["src/a.rs".to_string(), "src/b.rs".to_string()];
    let harness = store
        .propose_harness_change(ticket.id, "Refactor store", &files)
        .unwrap();
    assert_eq!(harness.status, ProposalStatus::Proposed);
    assert_eq!(harness.files, files);
    assert_eq!(
        store.get_harness_change(harness.id).unwrap().unwrap(),
        harness
    );
    assert_eq!(
        store.list_harness_changes(ticket.id).unwrap(),
        vec![harness.clone()]
    );

    store
        .set_harness_status(harness.id, ProposalStatus::Applied)
        .unwrap();
    assert_eq!(
        store
            .get_harness_change(harness.id)
            .unwrap()
            .unwrap()
            .status,
        ProposalStatus::Applied
    );
}

#[test]
fn ticket_view_and_board_assemble_related_records() {
    let store = Store::in_memory().unwrap();
    let ticket = store
        .create_ticket("Main", "body", vec![ac("a", "b")])
        .unwrap();
    store.create_ticket("Other", "body", vec![]).unwrap();

    let agent = store
        .create_agent(
            ticket.id,
            None,
            AgentRole::Worker,
            "task",
            "system",
            "model",
            &["read".to_string(), "write".to_string()],
        )
        .unwrap();
    assert_eq!(agent.status, AgentStatus::Starting);
    assert_eq!(agent.tools, vec!["read", "write"]);

    store
        .update_agent(
            agent.id,
            AgentStatus::Completed,
            Some(json!({ "ok": true })),
        )
        .unwrap();
    let updated = store.get_agent(agent.id).unwrap().unwrap();
    assert_eq!(updated.status, AgentStatus::Completed);
    assert_eq!(updated.report, Some(json!({ "ok": true })));
    assert!(updated.ended_at.is_some());
    assert_eq!(store.list_agents(ticket.id).unwrap(), vec![updated]);

    for n in 1..=3 {
        store
            .append_event(ticket.id, None, EventKind::Comment, json!({ "n": n }))
            .unwrap();
    }
    let question = store
        .create_question(ticket.id, None, "q", &["a".to_string()])
        .unwrap();
    let followup = store.propose_followup(ticket.id, "f", "b", vec![]).unwrap();
    let harness = store
        .propose_harness_change(ticket.id, "h", &["x".to_string()])
        .unwrap();

    let view = store.ticket_view(ticket.id, 2).unwrap().unwrap();
    assert_eq!(view.ticket.id, ticket.id);
    assert_eq!(view.agents.len(), 1);
    assert_eq!(
        view.events.iter().map(|e| e.seq).collect::<Vec<_>>(),
        vec![2, 3]
    );
    assert_eq!(view.questions, vec![question]);
    assert_eq!(view.followups, vec![followup]);
    assert_eq!(view.harness_changes, vec![harness]);

    assert!(store.ticket_view(9_999, 10).unwrap().is_none());

    let board = store.board().unwrap();
    assert_eq!(board.tickets.len(), 2);
    assert!(board.tickets.iter().any(|t| t.id == ticket.id));
    assert_eq!(board.event_id, store.latest_event_id().unwrap());
}

#[test]
fn migrations_are_idempotent_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ren.db");

    let first_id = {
        let store = Store::open(&path).unwrap();
        let ticket = store.create_ticket("persisted", "", vec![]).unwrap();
        assert_eq!(store.list_tickets().unwrap().len(), 1);
        ticket.id
    };

    {
        let store = Store::open(&path).unwrap();
        let tickets = store.list_tickets().unwrap();
        assert_eq!(tickets.len(), 1);
        assert_eq!(tickets[0].id, first_id);

        let second = store.create_ticket("second", "", vec![]).unwrap();
        assert_eq!(second.id, first_id + 1);
    }
}

#[test]
fn create_with_priority_labels_and_update_ticket() {
    let store = Store::in_memory().unwrap();
    let ticket = store
        .create_ticket_with(
            "Linear-like",
            "body",
            vec![ac("AC1", "works")],
            Priority::High,
            vec!["ui".to_string(), "board".to_string()],
        )
        .unwrap();
    assert_eq!(ticket.priority, Priority::High);
    assert_eq!(ticket.labels, vec!["ui".to_string(), "board".to_string()]);

    let updated = store
        .update_ticket(
            ticket.id,
            "Renamed",
            "new body",
            vec![ac("AC1", "still works"), ac("AC2", "is faster")],
            Priority::Urgent,
            vec!["ui".to_string()],
        )
        .unwrap();
    assert_eq!(updated.title, "Renamed");
    assert_eq!(updated.body, "new body");
    assert_eq!(updated.priority, Priority::Urgent);
    assert_eq!(updated.labels, vec!["ui".to_string()]);
    assert_eq!(updated.acceptance_criteria.len(), 2);

    let default = store.create_ticket("plain", "", vec![]).unwrap();
    assert_eq!(default.priority, Priority::None);
    assert!(default.labels.is_empty());
}

#[test]
fn human_interactions_are_recorded_and_listed() {
    let store = Store::in_memory().unwrap();
    let ticket = store.create_ticket("t", "b", vec![]).unwrap();
    let before = json!({ "title": "old" });
    let after = json!({ "title": "new" });

    let interaction = store
        .record_human_interaction(ticket.id, "ticket_edited", Some("ticket"), &before, &after)
        .unwrap();
    assert_eq!(interaction.ticket_id, ticket.id);
    assert_eq!(interaction.action, "ticket_edited");

    let listed = store.list_human_interactions(ticket.id, 10).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].before, before);
    assert_eq!(listed[0].after, after);
}
