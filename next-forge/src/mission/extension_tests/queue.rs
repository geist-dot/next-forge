//! Only the synthetic mission row is changed, through another connection.
use super::*;
use crate::dispatch::tests::{assert_unclaimed, job};
use rusqlite::types::Value as SqlValue;

fn queue(held: bool) -> Result<(Connection, Mission)> {
    let mid = setup(json!({"held":held}))?;
    let c = store::db()?;
    let m = load(&c, &mid)?;
    let lead = store::load(&c, &m.lead)?;
    assert_eq!(lead.status, "queued");
    assert_eq!(lead.schedule.held, held);
    let mut first = job("first", 0, 0);
    first.status = "done".into();
    store::save(&c, &mut first)?;
    let mut join = job("join", 0, 2);
    dispatch::configure(
        &c,
        &mut join,
        &json!({"waits":[
            {"id":first.id,"rev":first.rev},{"id":lead.id,"rev":lead.rev}
        ]}),
        true,
    )?;
    store::save(&c, &mut join)?;
    store::save(&c, &mut job("low", 1000, -2))?;
    Ok((c, m))
}

fn check_board(m: &Mission, owner_reason: &str, detail: &str) -> Result<()> {
    let board = crate::call(&json!({"cmd":"board"}))?;
    let entries = board["queue"].as_array().unwrap();
    let owner = entries.iter().find(|r| r["id"] == m.lead).unwrap();
    assert_eq!(owner["blocked"], owner_reason);
    assert_eq!(owner["managed"], true);
    let join = entries.iter().find(|r| r["id"] == "join").unwrap();
    assert_eq!(join["blocked"], detail);
    let inputs = join["inputs"].as_array().unwrap();
    assert_eq!(inputs.len(), 2);
    assert_eq!(inputs[0]["id"], "first");
    assert_eq!(inputs[0]["ready"], true);
    assert_eq!(inputs[0]["detail"], "completed");
    assert_eq!(inputs[0]["managed"], false);
    assert_eq!(inputs[1]["id"], m.lead);
    assert_eq!(inputs[1]["managed"], true);
    assert_eq!(inputs[1]["status"], "queued");
    assert_eq!(inputs[1]["currentRev"], 1);
    assert_eq!(inputs[1]["ready"], false);
    assert_eq!(inputs[1]["detail"], detail);
    Ok(())
}

fn missing_held(after_selection: bool) -> Result<()> {
    let (mut c, m) = queue(true)?;
    let writer = store::db()?;
    writer.execute(
        "CREATE TEMP TABLE saved AS SELECT * FROM missions WHERE id=?",
        [&m.id],
    )?;
    check_board(&m, "mission", "waiting")?;
    let mut attempts = dispatch::Interruptions::default();
    let selection = if after_selection {
        Some(attempts.select(&c)?.expect("independent ticket"))
    } else {
        None
    };
    assert_eq!(
        writer.execute("DELETE FROM missions WHERE id=?", [&m.id])?,
        1
    );
    let low = match selection {
        Some(s) => engine::claim(&mut c, &s, &mut attempts)?,
        None => engine::next_on(&mut c)?,
    }
    .expect("independent work must still start");
    assert_eq!(low.id, "low");
    assert!(!low.instance.is_empty());
    check_board(&m, "invalid_mission", "invalid_mission")?;
    assert!(engine::next_on(&mut c)?.is_none());
    assert_unclaimed(&c, &m.lead)?;
    assert_unclaimed(&c, "join")?;

    writer.execute("INSERT INTO missions SELECT * FROM saved", [])?;
    check_board(&m, "mission", "waiting")?;
    assert!(engine::next_on(&mut c)?.is_none());
    decide(&m.id, "start", json!({}))?;
    round("pass", "已核对恢复后的负责人交付")?;
    assert_eq!(load(&c, &m.id)?.phase, "delivered");
    let lead = store::load(&c, &m.lead)?;
    assert_unclaimed(&c, "join")?;
    let joined = engine::next_on(&mut c)?.expect("recovered join");
    assert_eq!(joined.id, "join");
    assert_eq!(joined.approved_inputs.len(), 1);
    let pin = &joined.approved_inputs[0];
    assert_eq!(pin.id, lead.id);
    assert_eq!(pin.rev, 1);
    assert_eq!(pin.approval, lead.approval_seq);
    assert_eq!(pin.digest, lead.digest);
    assert!(engine::next_on(&mut c)?.is_none());
    for work in ["low", "join"] {
        let count: i64 = c.query_row(
            "SELECT count(*) FROM events WHERE work=? AND kind='instance.claimed'",
            [work],
            |r| r.get(0),
        )?;
        assert_eq!(count, 1, "{work}");
    }
    Ok(())
}

#[test]
fn missing_held_mission_before_selection_is_local_to_its_branch() -> Result<()> {
    missing_held(false)
}

#[test]
fn missing_held_mission_before_confirmation_preserves_independent_claim() -> Result<()> {
    missing_held(true)
}

#[test]
fn malformed_working_mission_cannot_start_or_hide_healthy_work() -> Result<()> {
    let (mut c, m) = queue(false)?;
    let writer = store::db()?;
    let mut wrong_id = m.clone();
    wrong_id.id = "wrong".into();
    let mut wrong_phase = m.clone();
    wrong_phase.phase = "held".into();
    for body in [
        SqlValue::Text("{".into()),
        SqlValue::Text("{}".into()),
        SqlValue::Blob(vec![0x80]),
        SqlValue::Text(serde_json::to_string(&wrong_id)?),
        SqlValue::Text(serde_json::to_string(&wrong_phase)?),
    ] {
        let mut attempts = dispatch::Interruptions::default();
        let selected = attempts.select(&c)?.expect("working lead");
        writer.execute("UPDATE missions SET body=? WHERE id=?", params![body, m.id])?;
        assert!(engine::claim(&mut c, &selected, &mut attempts)?.is_none());
        check_board(&m, "invalid_mission", "invalid_mission")?;
        assert_eq!(dispatch::next(&c)?.unwrap().id, "low");
        let low = dispatch::preflight(&c)?.unwrap();
        assert_unclaimed(&c, &m.lead)?;
        assert_unclaimed(&c, "join")?;
        writer.execute(
            "UPDATE missions SET body=? WHERE id=?",
            params![serde_json::to_string(&m)?, m.id],
        )?;
        check_board(&m, "", "waiting")?;
        assert!(store::tx_on(&mut c, |db| low.confirm(db))?.is_none());
        assert_eq!(dispatch::next(&c)?.unwrap().id, m.lead);
    }
    writer.execute("UPDATE missions SET body='{' WHERE id=?", [&m.id])?;
    assert_eq!(engine::next_on(&mut c)?.unwrap().id, "low");
    assert!(engine::next_on(&mut c)?.is_none());
    let healthy = execute(&json!({"cmd":"mission_new","mode":"lab","op":id(),
        "changeScope":{"files":["result.txt"]}}))?;
    round("pass", "独立委托仍能封存和交还")?;
    assert_eq!(status(text(&healthy, "id"))?["phase"], "delivered");
    assert_unclaimed(&c, &m.lead)?;
    assert_unclaimed(&c, "join")?;
    Ok(())
}

#[test]
fn mission_query_failure_still_aborts_board_and_dispatch() -> Result<()> {
    setup(json!({"held":true}))?;
    let mut c = store::db()?;
    store::save(&c, &mut job("low", 1000, -2))?;
    // No waits, so only the owner's own admission read needs this table.
    let selected = dispatch::preflight(&c)?.unwrap();
    c.execute_batch("DROP TABLE missions")?;
    assert!(tick().is_err());
    assert!(dispatch::board(&c).is_err());
    assert!(engine::next_on(&mut c).is_err());
    assert!(store::tx_on(&mut c, |db| selected.confirm(db)).is_err());
    assert_unclaimed(&c, "low")
}
