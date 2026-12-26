use super::*;

fn text(value: &str) -> Text {
    value.encode_utf16().collect()
}

fn input(id: &str, file: &str, metadata: bool) -> AgentRegistration {
    AgentRegistration {
        agent_id: text(id),
        session_id: text("session"),
        project_hash: text("project"),
        file_path: text(file),
        started_at: text("2026-12-25T00:00:00.000Z"),
        last_activity_at: 10.0,
        file_size: 5.0,
        description: None,
        metadata,
    }
}

#[test]
fn a_sidecar_upgrade_retires_its_reader_and_fences_the_old_roster_receipt() {
    let mut sources = SubagentSources::default();
    let id = text("a");
    let sidecar = text("agent-a.meta.json");
    let first = sources
        .register_agent(input("a", "agent-a.meta.json", true))
        .unwrap();
    assert!(!first.updated);
    let generation = first.row.generation;
    let read = sources.begin_read(&sidecar, generation).unwrap();
    let upgraded = sources
        .register_agent(input("a", "agent-a.jsonl", false))
        .unwrap();
    assert!(upgraded.updated);
    assert_eq!(upgraded.retired.len(), 1);
    assert_eq!(upgraded.retired[0].generation, generation);
    assert!(
        sources
            .finish_read(&sidecar, generation, read.ticket, Some(70.0))
            .is_none()
    );
    assert!(sources.complete_agent(&id, generation).is_none());
    assert!(sources.remove_agent(&id, generation).is_none());
    assert!(
        sources
            .register_agent(input("a", "agent-a.meta.json", true))
            .is_none()
    );
    assert_eq!(
        sources.agent(&id).unwrap().generation,
        upgraded.row.generation
    );
}

#[test]
fn pruning_clears_expired_rows_and_their_sources_but_keeps_active_rows() {
    let mut sources = SubagentSources::default();
    let completed = sources
        .register_agent(input("a", "agent-a.jsonl", false))
        .unwrap()
        .row;
    let idle = sources
        .register_agent(input("b", "agent-b.jsonl", false))
        .unwrap()
        .row;
    sources
        .register_agent(input("c", "agent-c.jsonl", false))
        .unwrap();
    sources
        .complete_agent(&completed.info.agent_id, completed.generation)
        .unwrap();
    sources
        .agent_current_mut(&idle.info.agent_id, idle.generation)
        .unwrap()
        .idle();
    let retired = sources.prune_agents(COMPLETED_AGE_MS + 11.0);
    assert_eq!(retired.len(), 1);
    assert!(sources.source(&completed.info.file_path).is_none());
    assert_eq!(sources.agents().count(), 2);
    let retired = sources.prune_agents(IDLE_AGE_MS + 11.0);
    assert_eq!(retired.len(), 1);
    assert!(sources.source(&idle.info.file_path).is_none());
    assert!(sources.agent(&text("c")).unwrap().active());
}
