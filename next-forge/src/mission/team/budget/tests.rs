use super::*;

fn fixture(q: Value) -> Result<(Mission, Team, Work)> {
    let m = Mission {
        id: "example".into(),
        phase: "working".into(),
        lead: "a".into(),
        review: true,
        ..Default::default()
    };
    let goal = driver::goal::Version::select(Some("goal".into()))?;
    let mut t = configure(&m, &q, "goal", &goal)?;
    if t.initial == 2 {
        t.add("a".into(), "lead");
        t.add("b".into(), "builder");
    } else {
        t.add("a".into(), "solo");
        t.add("b".into(), "auditor");
    }
    t.used = vec![now(), now()];
    t.read_version = t.version;
    let w = Work {
        id: m.lead.clone(),
        mission: m.id.clone(),
        duty: "lead".into(),
        status: "done".into(),
        rev: 1,
        ..Default::default()
    };
    Ok((m, t, w))
}

#[test]
fn optional_reassignment_would_use_the_final_review_window() -> Result<()> {
    // Two starts at zero, two more available after ten minutes. A trial
    // or a separate acceptance pushes the final review into minute twenty.
    let (m, mut t, w) = fixture(json!({
        "startRoles":2, "windowTurns":2, "teamDeadlineAt":now()+700_000
    }))?;
    assert!(t.budget(&m)["availableTurns"].as_u64().unwrap() >= 3);
    for (jobs, accept) in [(1, false), (0, true)] {
        let error = t.ensure_proposal(&m, &w, true, jobs, accept).unwrap_err();
        assert!(error.to_string().contains("截止时间"), "{error:#}");
    }
    t.ensure_proposal(&m, &w, true, 0, false)?;
    t.stage = "blocked".into();
    t.retry_stage = "working".into();
    t.pending = vec![1];
    assert!(t.ensure_retry(&m, &w).is_err());
    assert_eq!(t.used.len(), 2);
    assert!(t.locked.is_empty());
    t.schedule.deadline_at = Some(now() + 1_300_000);
    t.ensure_retry(&m, &w)?;
    t.stage = "working".into();
    t.pending.clear();
    t.ensure_proposal(&m, &w, true, 1, false)?;
    Ok(())
}

#[test]
fn evidence_fits_without_a_trial_but_retrying_the_trial_does_not() -> Result<()> {
    let (m, mut t, w) = fixture(json!({
        "teamDeadlineAt":now()+150_000,
        "teamEstimatesMs":{"lead":30_000,"audit":30_000,"member":240_000,"review":30_000}
    }))?;
    t.stage = "correction".into();
    t.ensure_reread(&m, &w)?;
    t.stage = "decision".into();
    assert!(t.ensure_proposal(&m, &w, true, 1, false).is_err());
    t.ensure_proposal(&m, &w, false, 0, false)?;
    t.stage = "blocked".into();
    t.retry_stage = "audit".into();
    t.pending = vec![1];
    t.ensure_retry(&m, &w)?;
    t.retry_stage = "handoff".into();
    assert!(t.ensure_retry(&m, &w).is_err());
    t.retry_stage = "audit".into();
    t.schedule.deadline_at = Some(now() + 60_000);
    assert!(t.ensure_retry(&m, &w).is_err());
    t.stage = "correction".into();
    t.pending.clear();
    assert!(t.ensure_reread(&m, &w).is_err());
    Ok(())
}

#[test]
fn optional_work_respects_active_and_queued_lead_time() -> Result<()> {
    let (m, mut t, mut w) = fixture(json!({
        "startRoles":2,"teamDeadlineAt":now()+800_000,
        "teamEstimatesMs":{"lead":240_000,"member":10_000,"review":10_000}
    }))?;
    t.schedule.deadline_at = Some(now() + 330_000);
    t.ensure_proposal(&m, &w, true, 1, false)?;
    w.status = "running".into();
    w.run_ms = now();
    assert!(t.ensure_proposal(&m, &w, true, 1, false).is_err());
    w.status = "queued".into();
    t.locked.insert(w.id.clone(), w.rev);
    assert!(t.ensure_proposal(&m, &w, true, 1, false).is_err());
    t.schedule.deadline_at = None;
    t.ensure_proposal(&m, &w, true, 1, false)?;
    Ok(())
}

#[test]
fn proposed_job_preserves_unspent_repairs_and_pending_peer_integration() -> Result<()> {
    let (mut m, mut t, w) = fixture(json!({
        "startRoles":2, "teamDeadlineAt":now()+800_000,
        "teamEstimatesMs":{"lead":120_000,"member":10_000,"review":120_000}
    }))?;
    t.schedule.deadline_at = Some(now() + 330_000);
    // The immediate trial + integration + review fits in 250s. A future
    // repair adds 240s, an unconsumed external submission adds 120s.
    t.ensure_proposal(&m, &w, true, 1, false)?;
    m.limit = 1;
    assert!(t.ensure_proposal(&m, &w, true, 1, false).is_err());
    m.fixes = 1;
    t.ensure_proposal(&m, &w, true, 1, false)?;
    m.peer = true;
    assert!(t.ensure_proposal(&m, &w, true, 1, false).is_err());
    m.submission = json!({"sha256":"example"});
    m.incorporated = "example".into();
    t.ensure_proposal(&m, &w, true, 1, false)?;
    Ok(())
}

#[test]
fn schedule_overrun_cannot_undo_receipts_or_prevent_parking_and_closure() -> Result<()> {
    let (mut m, mut t, w) = fixture(json!({"startRoles":2}))?;
    t.members[1].receipt = json!({"work":"b","role":"builder"});
    t.schedule.deadline_at = Some(now() - 1);
    t.ensure_proposal(&m, &w, true, 0, false)?;
    t.ensure_review(&m)?;
    let c = Connection::open_in_memory()?;
    c.execute_batch("CREATE TABLE works(id TEXT PRIMARY KEY,status TEXT,body TEXT);")?;
    m.team = Some(t);
    for phase in ["working", "paused", "cancelled"] {
        m.phase = phase.into();
        Team::reconcile(&c, &mut m)?;
        let saved = m.team.as_ref().unwrap();
        assert_eq!(saved.members[1].receipt["work"], "b");
        assert_eq!(saved.used.len(), 2);
    }
    Ok(())
}
