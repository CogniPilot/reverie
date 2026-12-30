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
fn liveness_requires_old_files_and_a_census_for_the_unchanged_transcript() {
    let mut sources = SubagentSources::default();
    let id = text("a");
    let row = sources
        .register_agent(input("a", "agent-a.jsonl", false))
        .unwrap()
        .row;
    let check = |sources: &mut SubagentSources| sources.liveness_checks().pop().unwrap();
    let recent = check(&mut sources);
    assert_eq!(recent.path(), text("agent-a.jsonl"));
    assert!(recent.check_process(30_000.0, Some(1.0)).is_none());
    let check_stale =
        |sources: &mut SubagentSources| check(sources).check_process(30_000.0, Some(0.0)).unwrap();
    let unavailable = check(&mut sources).check_process(30_000.0, None).unwrap();
    assert_eq!(unavailable.session(), text("session"));
    drop(unavailable);
    assert!(sources.agent(&id).unwrap().active());
    let queued = check_stale(&mut sources);
    sources.notice_change(&text("agent-a.jsonl"));
    assert!(queued.settle(&mut sources, None).is_none());
    let before = check_stale(&mut sources);
    sources
        .agent_current_mut(&id, row.generation)
        .unwrap()
        .observe_file(10.0, 5.0);
    assert!(before.settle(&mut sources, None).is_none());
    let before = check_stale(&mut sources);
    sources
        .agent_current_mut(&id, row.generation)
        .unwrap()
        .count_entry();
    assert!(before.settle(&mut sources, Some(42)).is_none());
    assert_eq!(sources.agent(&id).unwrap().pid, None);
    let superseded = check_stale(&mut sources);
    let found = check_stale(&mut sources);
    assert!(superseded.settle(&mut sources, None).is_none());
    assert!(found.settle(&mut sources, Some(53)).is_none());
    assert_eq!(sources.agent(&id).unwrap().pid, Some(53));
    let complete = check_stale(&mut sources)
        .settle(&mut sources, None)
        .unwrap();
    assert!(!complete.active());
    assert!(sources.liveness_checks().is_empty());
}

#[test]
fn a_read_overlapping_a_census_holds_completion_until_the_next_census() {
    let mut sources = SubagentSources::default();
    let row = sources
        .register_agent(input("a", "agent-a.jsonl", false))
        .unwrap()
        .row;
    let file = sources.liveness_checks().pop().unwrap();
    let check = file.check_process(1.0, None).unwrap();
    let path = &row.info.file_path;
    let read = sources.begin_read(path, row.generation).unwrap();
    assert!(sources.liveness_checks().is_empty());
    assert_eq!(read.finish(&mut sources, Some(15.0)), Some(false));
    assert!(check.settle(&mut sources, None).is_none());
    assert_eq!(sources.liveness_checks().len(), 1);
}

#[test]
fn process_checks_cannot_cross_rosters_restarts_or_pending_stops() {
    let mut sources = SubagentSources::default();
    let mut other = SubagentSources::default();
    let register = |sources: &mut SubagentSources| {
        sources
            .register_agent(input("a", "agent-a.jsonl", false))
            .unwrap();
    };
    let check = |sources: &mut SubagentSources| {
        sources
            .liveness_checks()
            .pop()
            .unwrap()
            .check_process(1.0, None)
            .unwrap()
    };
    register(&mut sources);
    register(&mut other);
    let original = check(&mut sources);
    assert!(check(&mut other).settle(&mut sources, None).is_none());
    sources.clear();
    register(&mut sources);
    let current = check(&mut sources);
    assert!(original.settle(&mut sources, None).is_none());
    let stop = sources.stop_agent(&text("a")).unwrap();
    assert!(current.settle(&mut sources, None).is_none());
    assert!(sources.agent(&text("a")).unwrap().active());
    drop(stop);
    assert!(check(&mut sources).settle(&mut sources, None).is_some());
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
    assert!(read.finish(&mut sources, Some(70.0)).is_none());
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

#[test]
fn removal_checks_the_bound_session_and_pending_stop_even_after_eviction() {
    let mut sources = SubagentSources::default();
    let original = sources.roster(&text("session"));
    let unrelated = sources.roster(&text("other"));
    assert!(original.empty_in(&sources));
    assert!(!original.empty_in(&SubagentSources::default()));
    let row = sources
        .register_agent(input("a", "a.jsonl", false))
        .unwrap()
        .row;
    assert!(!original.empty_in(&sources));
    assert!(unrelated.empty_in(&sources));
    let stop = sources.stop_agent(&text("a")).unwrap();
    sources.remove_agent(&text("a"), row.generation).unwrap();
    assert!(!original.empty_in(&sources));
    drop(stop);
    assert!(original.empty_in(&sources));
    sources.clear();
    assert!(!original.empty_in(&sources));
}

#[test]
fn a_single_stop_requires_an_unambiguous_session_and_exact_exit() {
    let mut sources = SubagentSources::default();
    let row = sources
        .register_agent(input("a", "a.jsonl", false))
        .unwrap()
        .row;
    let mut stop = sources.stop_agent(&text("a")).unwrap();
    assert!(sources.stop_agent(&text("a")).is_none());
    assert!(
        sources
            .stop_session_agents(&text("project"), text("session"))
            .is_err()
    );
    assert!(sources.complete_agent(&text("a"), row.generation).is_none());
    assert!(!stop.admit(&sources, vec![]));
    assert!(!stop.admit(&sources, vec![42, 43]));
    assert!(!stop.admit(&sources, vec![1]));
    assert!(stop.admit(&sources, vec![42]));
    assert!(!stop.admit(&sources, vec![42]));
    assert!(stop.finish(&mut sources, &[43]).is_none());
    assert!(sources.agent(&text("a")).unwrap().active());
    let mut next = sources.stop_agent(&text("a")).unwrap();
    assert!(next.admit(&sources, vec![42]));
    assert_eq!(next.finish(&mut sources, &[42]).unwrap().len(), 1);
    assert!(sources.stop_agent(&text("a")).is_none());
}

#[test]
fn a_shared_session_requires_the_whole_roster_and_distinct_processes() {
    let mut sources = SubagentSources::default();
    sources
        .register_agent(input("a", "a.jsonl", false))
        .unwrap();
    sources
        .register_agent(input("b", "b.jsonl", false))
        .unwrap();
    assert!(sources.stop_agent(&text("a")).is_none());
    assert!(
        sources
            .stop_session_agents(&text("other"), text("session"))
            .is_err()
    );
    let mut stop = sources
        .stop_session_agents(&text("project"), text("session"))
        .unwrap()
        .unwrap();
    assert!(!stop.admit(&sources, vec![42]));
    assert!(!stop.admit(&sources, vec![42, 42]));
    assert!(stop.admit(&sources, vec![42, 43]));
    assert!(stop.finish(&mut sources, &[42]).is_none());
    assert!(sources.agents().all(AgentRow::active));
    let mut next = sources
        .stop_session_agents(&text("project"), text("session"))
        .unwrap()
        .unwrap();
    assert!(next.admit(&sources, vec![42, 43]));
    assert_eq!(next.finish(&mut sources, &[42, 43]).unwrap().len(), 2);
    assert!(!sources.agents().any(AgentRow::active));
    assert!(matches!(
        sources.stop_session_agents(&text("project"), text("session")),
        Ok(None)
    ));
}

#[test]
fn a_replacement_during_census_or_exit_wait_revokes_the_stop() {
    let mut sources = SubagentSources::default();
    sources
        .register_agent(input("a", "a.jsonl", false))
        .unwrap();
    let mut stale = sources.stop_agent(&text("a")).unwrap();
    sources
        .register_agent(input("a", "b.jsonl", false))
        .unwrap();
    assert!(!stale.admit(&sources, vec![42]));
    drop(stale);
    let mut stop = sources.stop_agent(&text("a")).unwrap();
    assert!(stop.admit(&sources, vec![42]));
    sources.clear();
    sources
        .register_agent(input("a", "a.jsonl", false))
        .unwrap();
    assert!(stop.finish(&mut sources, &[42]).is_none());
    assert!(sources.agent(&text("a")).unwrap().active());
}
