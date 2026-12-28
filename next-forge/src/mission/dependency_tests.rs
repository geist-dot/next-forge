use super::*;
use crate::dispatch::tests::{
    assert_unclaimed, check_queue, database, enqueue, job, legacy_tickets, stage_bound,
};

// Run the host's creation and approval transitions without starting a daemon.
fn delivered(c: &Connection) -> Result<(Mission, Work, PathBuf)> {
    let mut m = create(c, &json!({"mode":"lab","review":false}), None)?;
    let mut lead = store::load(c, &m.lead)?;
    assert_eq!(lead.duty, "lead");
    assert!(lead.release_rules.as_ref().unwrap().structured);
    let dir = stage_bound(c, &mut lead)?;
    let packet = clearance::review(
        c,
        &json!({"id":lead.id,"rev":lead.rev,"seq":lead.candidate_seq}),
    )?;
    m.phase = "ready".into();
    m.basis = text(&packet, "reviewBasis").into();
    flow::change(
        c,
        &mut m,
        &json!({
            "action":"approve","confirm":true,"seq":lead.candidate_seq,
            "checks":[{"status":"pass","actual":"已核对","evidence":"交付记录"}]
        }),
        Some(&packet),
    )?;
    save(c, &mut m)?;
    assert_eq!(m.phase, "delivered");
    let lead = store::load(c, &m.lead)?;
    assert_eq!(lead.status, "released");
    Ok((m, lead, dir))
}

fn lose_release_records(c: &Connection, lead: &Work) -> Result<()> {
    c.execute("DELETE FROM release_contracts WHERE work=?", [&lead.id])?;
    c.execute(
        "UPDATE works SET body=json_remove(body,'$.releaseRules','$.candidate_seq','$.approval_seq')
         WHERE id=?",
        [&lead.id],
    )?;
    c.execute("DELETE FROM events WHERE work=?", [&lead.id])?;
    c.execute(
        "DELETE FROM ops WHERE json_extract(body,'$.id')=?",
        [&lead.id],
    )?;
    Ok(())
}

#[test]
fn lead_identity_alone_blocks_a_resumed_child_without_taking_the_slot() -> Result<()> {
    let mut c = database()?;
    let (_, lead, dir) = delivered(&c)?;
    enqueue(&c, "child", &lead, true)?;
    legacy_tickets(&c)?;
    let file = dir.join("project").join("other");
    fs::write(&file, "v2")?;
    lose_release_records(&c, &lead)?;
    c.execute_batch("DELETE FROM missions; DELETE FROM mission_log;")?;
    check_queue(&c, &[("child", "held")])?;
    store::apply_inside(
        &c,
        &json!({"cmd":"schedule","id":"child","rev":1,"op":id(),"held":false}),
        None,
        None,
    )?;
    assert!(!store::load(&c, "child")?.schedule.wait_requires_release);
    store::save(&c, &mut job("fallback", 50, -2))?;
    let view = dispatch::board(&c)?;
    assert_eq!(engine::next_on(&mut c)?.unwrap().id, "fallback");
    assert_eq!(view["queue"][1]["id"], "child");
    assert_eq!(view["queue"][1]["blocked"], "invalid_release");
    assert_unclaimed(&c, "child")?;
    fs::write(file, "v1")?;
    assert!(engine::next_on(&mut c)?.is_none());
    assert_unclaimed(&c, "child")
}

#[test]
fn independent_lead_records_prevent_downgrade_when_membership_is_lost() -> Result<()> {
    let mut c = database()?;
    let (m, lead, _) = delivered(&c)?;
    lose_release_records(&c, &lead)?;
    c.execute(
        "UPDATE works SET body=json_remove(body,'$.mission','$.duty') WHERE id=?",
        [&lead.id],
    )?;
    enqueue(&c, "child", &lead, false)?;
    c.execute(
        "INSERT INTO mission_ops VALUES('op','signature',?)",
        [json!({"id":m.id,"lead":lead.id,"phase":m.phase,"epoch":m.epoch,"op":"op"}).to_string()],
    )?;
    for remove in [
        "DELETE FROM mission_log; DELETE FROM mission_ops;",
        "DELETE FROM missions; DELETE FROM mission_ops;",
        "DELETE FROM missions; DELETE FROM mission_log;",
    ] {
        let tx = c.transaction()?;
        tx.execute_batch(remove)?;
        check_queue(&tx, &[("child", "invalid_release")])?;
        tx.rollback()?;
    }
    let reviewer = agent::child(&c, &m, &lead, "review", "只读核对")?;
    let mut member = store::load(&c, &reviewer)?;
    member.status = "done".into();
    store::save(&c, &mut member)?;
    c.execute_batch("DELETE FROM missions; DELETE FROM mission_log; DELETE FROM mission_ops;")?;
    check_queue(&c, &[("child", "invalid_release")])?;
    assert!(engine::next_on(&mut c)?.is_none());
    assert_unclaimed(&c, "child")
}

#[test]
fn delivered_lead_requires_the_same_approved_checks_and_basis_at_claim() -> Result<()> {
    let mut c = database()?;
    let (m, lead, dir) = delivered(&c)?;
    enqueue(&c, "child", &lead, false)?;
    check_queue(&c, &[("child", "")])?;
    for change in [
        "UPDATE missions SET body=json_set(body,'$.basis','changed')",
        "UPDATE missions SET body=json_set(body,'$.verdict[0].status','fail')",
        "UPDATE missions SET body=json_set(body,'$.lead','another')",
        "UPDATE missions SET body=json_set(body,'$.phase','ready')",
        "UPDATE missions SET phase='ready'",
        "UPDATE works SET body=json_remove(body,'$.mission','$.duty') WHERE status='released'",
        "DELETE FROM missions",
    ] {
        let selection = dispatch::preflight(&c)?.unwrap();
        let tx = c.transaction()?;
        tx.execute(change, [])?;
        assert!(selection.confirm(&tx)?.is_none(), "{change}");
        check_queue(&tx, &[("child", "invalid_release")])?;
        tx.rollback()?;
    }
    fs::write(dir.join("project").join("other"), "v2")?;
    assert!(engine::next_on(&mut c)?.is_none());
    assert_unclaimed(&c, "child")?;
    fs::write(dir.join("project").join("other"), "v1")?;
    assert_eq!(engine::next_on(&mut c)?.unwrap().id, "child");
    assert_eq!(load(&c, &m.id)?.phase, "delivered");
    Ok(())
}

#[test]
fn finished_review_and_consult_do_not_require_the_leads_approval() -> Result<()> {
    let mut c = database()?;
    let (m, lead, _) = delivered(&c)?;
    for duty in ["review", "consult"] {
        let key = agent::child(&c, &m, &lead, duty, "只读核对")?;
        let mut member = store::load(&c, &key)?;
        member.status = "done".into();
        store::save(&c, &mut member)?;
        enqueue(&c, duty, &member, false)?;
    }
    lose_release_records(&c, &lead)?;
    check_queue(&c, &[("review", ""), ("consult", "")])?;
    assert_eq!(engine::next_on(&mut c)?.unwrap().id, "review");
    assert_eq!(engine::next_on(&mut c)?.unwrap().id, "consult");
    Ok(())
}

#[test]
fn completed_consult_still_needs_an_intact_mission_record() -> Result<()> {
    let mut c = database()?;
    let (m, lead, _) = delivered(&c)?;
    let key = agent::child(&c, &m, &lead, "consult", "只读核对")?;
    let mut member = store::load(&c, &key)?;
    member.status = "done".into();
    store::save(&c, &mut member)?;
    enqueue(&c, "child", &member, false)?;
    let selection = dispatch::preflight(&c)?.unwrap();
    let tx = c.transaction()?;
    tx.execute("DELETE FROM missions WHERE id=?", [&m.id])?;
    assert!(selection.confirm(&tx)?.is_none());
    check_queue(&tx, &[("child", "invalid_mission")])?;
    assert_unclaimed(&tx, "child")?;
    tx.rollback()?;
    assert_eq!(engine::next_on(&mut c)?.unwrap().id, "child");
    Ok(())
}

#[test]
fn unrelated_legacy_work_is_not_a_lead_even_with_damaged_mission_records() -> Result<()> {
    let mut c = database()?;
    let (m, lead, _) = delivered(&c)?;
    let mut parent = job("legacy", 3, 0);
    parent.status = "released".into();
    store::save(&c, &mut parent)?;
    let mut unrelated = job("plain", 4, 0);
    unrelated.parent = parent.id.clone();
    unrelated.status = "done".into();
    store::save(&c, &mut unrelated)?;
    log(&c, &m, "message", json!({"lead":parent.id}))?;
    c.execute_batch(
        "DROP INDEX mission_receipt_by_lead;
         INSERT INTO mission_ops VALUES('broken','signature','{');
         INSERT INTO missions VALUES('broken','delivered','{',0);
         INSERT INTO mission_log(mission,body) VALUES('broken','{');",
    )?;
    c.execute_batch(store::MISSION_LEAD_INDEXES)?;
    c.execute_batch(store::MISSION_LEAD_INDEXES)?;
    enqueue(&c, "child", &parent, false)?;
    enqueue(&c, "managed", &lead, false)?;
    check_queue(&c, &[("child", ""), ("managed", "")])?;
    assert_eq!(engine::next_on(&mut c)?.unwrap().id, "child");
    Ok(())
}

#[test]
fn second_lead_must_still_be_delivered_when_join_is_claimed() -> Result<()> {
    let mut c = database()?;
    let (_, a, _) = delivered(&c)?;
    let (mission, b, _) = delivered(&c)?;
    let mut join = job("join", 0, 0);
    dispatch::configure(
        &c,
        &mut join,
        &json!({"waits":[
            {"id":a.id,"rev":a.rev},{"id":b.id,"rev":b.rev}
        ]}),
        true,
    )?;
    store::save(&c, &mut join)?;
    let selected = dispatch::preflight(&c)?.unwrap();
    let tx = c.transaction()?;
    tx.execute(
        "UPDATE missions SET phase='ready' WHERE id=?",
        [&mission.id],
    )?;
    assert!(selected.confirm(&tx)?.is_none());
    let view = dispatch::board(&tx)?;
    assert_eq!(view["queue"][0]["inputs"][0]["detail"], "approved");
    assert_eq!(view["queue"][0]["inputs"][1]["detail"], "invalid_approval");
    assert_unclaimed(&tx, "join")?;
    tx.rollback()?;
    let claimed = engine::next_on(&mut c)?.unwrap();
    assert_eq!(claimed.approved_inputs[1].approval, b.approval_seq);
    Ok(())
}
