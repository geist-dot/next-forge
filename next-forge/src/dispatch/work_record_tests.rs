//! A broken ordinary work record must block only its dependants. All fixtures
//! use the in-memory dispatch database, including the engine's claim transaction.
use super::tests::{assert_unclaimed, database, job};
use super::*;

fn joined_queue(held: bool) -> Result<Connection> {
    let c = database()?;
    let mut a = job("a", 1, 0);
    a.status = "done".into();
    store::save(&c, &mut a)?;
    let mut b = job("b", 2, 0);
    if held {
        b.schedule.held = true;
    } else {
        b.status = "done".into();
    }
    store::save(&c, &mut b)?;
    let mut join = job("join", 0, 2);
    configure(
        &c,
        &mut join,
        &json!({"waits":[{"id":"a","rev":1},{"id":"b","rev":1}]}),
        true,
    )?;
    store::save(&c, &mut join)?;
    store::save(&c, &mut job("independent", 20, -2))?;
    Ok(c)
}

fn break_second(c: &Connection, revision: Option<&str>) -> Result<String> {
    let original: String = c.query_row("SELECT body FROM works WHERE id='b'", [], |r| r.get(0))?;
    let changed = match revision {
        Some(raw) => c.execute(
            "UPDATE works SET body=json_set(body,'$.rev',json(?1)) WHERE id='b'",
            [raw],
        )?,
        None => c.execute("UPDATE works SET body='{' WHERE id='b'", [])?,
    };
    assert_eq!(changed, 1);
    Ok(original)
}

fn check_inputs(c: &Connection) -> Result<()> {
    let view = board(c)?;
    let entry = view["queue"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "join")
        .expect("the dependent must remain visible");
    let inputs = entry["inputs"].as_array().unwrap();
    assert_eq!(inputs.len(), 2);
    assert_eq!(inputs[0]["id"], "a");
    assert_eq!(inputs[0]["ready"], true);
    assert_eq!(inputs[1]["id"], "b");
    assert_eq!(inputs[1]["rev"], 1);
    assert_eq!(inputs[1]["ready"], false, "{entry}");
    assert_eq!(entry["blocked"], "invalid_work");
    assert_eq!(inputs[1]["detail"], "invalid_work");
    assert!(inputs[1]["currentRev"].is_null());
    assert!(store::load(c, "b").is_err());
    assert_unclaimed(c, "join")
}

fn check_recovery(c: &mut Connection, original: String, held: bool) -> Result<()> {
    // The independent work was claimed. There must be no other eligible ticket.
    assert!(engine::next_on(c)?.is_none());
    assert_unclaimed(c, "join")?;
    assert_eq!(
        c.execute("UPDATE works SET body=?1 WHERE id='b'", [original])?,
        1
    );
    if held {
        // Repair alone must not override the original hold or satisfy the join.
        assert_unclaimed(c, "b")?;
        assert!(engine::next_on(c)?.is_none());
        assert_unclaimed(c, "join")?;
        let mut b = store::load(c, "b")?;
        assert!(b.schedule.held);
        configure(c, &mut b, &json!({"held":false}), false)?;
        store::save(c, &mut b)?;
        let mut b = engine::next_on(c)?.expect("restored second parent");
        assert_eq!(b.id, "b");
        assert!(engine::next_on(c)?.is_none());
        b.status = "done".into();
        store::save(c, &mut b)?;
    }
    let claimed = engine::next_on(c)?.expect("both original revisions are done");
    assert_eq!(claimed.id, "join");
    assert_eq!(claimed.rev, 1);
    assert!(claimed.approved_inputs.is_empty());
    assert!(engine::next_on(c)?.is_none());
    for work in ["join", "independent"] {
        let count: i64 = c.query_row(
            "SELECT count(*) FROM events WHERE work=?1 AND rev=1 AND kind='instance.claimed'",
            [work],
            |r| r.get(0),
        )?;
        assert_eq!(count, 1, "{work}");
    }
    Ok(())
}

// json_extract alone maps true to integer 1. The pinned revision is a JSON integer.
const INVALID_REVISIONS: [&str; 8] = ["true", r#""1""#, "1.0", "null", "{}", "0", "-1", "[]"];

#[test]
fn invalid_second_revision_before_selection_only_blocks_the_join() -> Result<()> {
    for raw in INVALID_REVISIONS {
        let mut c = joined_queue(false)?;
        let original = break_second(&c, Some(raw))?;
        check_inputs(&c)?;
        assert_eq!(engine::next_on(&mut c)?.unwrap().id, "independent", "{raw}");
        check_recovery(&mut c, original, false)?;
    }
    Ok(())
}

#[test]
fn invalid_second_revision_after_selection_cannot_claim_the_join() -> Result<()> {
    for raw in INVALID_REVISIONS {
        let mut c = joined_queue(false)?;
        let choice = preflight(&c)?.expect("initially ready");
        assert_eq!(choice.work.id, "join");
        let original = break_second(&c, Some(raw))?;
        // No board lookup or second preflight before the actual write-side check.
        let claimed = engine::claim(&mut c, &choice, &mut Interruptions::default())?;
        assert!(claimed.is_none(), "stale selection accepted for {raw}");
        check_inputs(&c)?;
        assert_eq!(engine::next_on(&mut c)?.unwrap().id, "independent");
        check_recovery(&mut c, original, false)?;
    }
    Ok(())
}

#[test]
fn unreadable_held_parent_cannot_freeze_selection_or_confirmation() -> Result<()> {
    for damage in [Some(r#""1""#), Some("true"), None] {
        for after_selection in [false, true] {
            let mut c = joined_queue(true)?;
            let prior = if after_selection {
                let choice = preflight(&c)?.unwrap();
                assert_eq!(choice.work.id, "independent");
                Some(choice)
            } else {
                None
            };
            let original = break_second(&c, damage)?;
            let claimed = match prior {
                Some(choice) => engine::claim(&mut c, &choice, &mut Interruptions::default())?,
                None => None,
            };
            check_inputs(&c)?;
            let work = match claimed {
                Some(work) => work,
                None => engine::next_on(&mut c)?.expect("healthy ticket still eligible"),
            };
            assert_eq!(work.id, "independent");
            check_recovery(&mut c, original, true)?;
        }
    }
    Ok(())
}

#[test]
fn truncated_or_mismatched_parent_identity_blocks_both_passes() -> Result<()> {
    for damage in [
        "json_remove(body,'$.rev')",
        "json_set(body,'$.id','a')",
        "json_set(body,'$.status','released')",
        "json_set(body,'$.schedule',1)",
        "'{'",
        "NULL",
    ] {
        let mut c = joined_queue(false)?;
        let choice = preflight(&c)?.unwrap();
        let original: String =
            c.query_row("SELECT body FROM works WHERE id='b'", [], |r| r.get(0))?;
        c.execute(&format!("UPDATE works SET body={damage} WHERE id='b'"), [])?;
        assert!(engine::claim(&mut c, &choice, &mut Interruptions::default())?.is_none());
        check_inputs(&c)?;
        assert_eq!(engine::next_on(&mut c)?.unwrap().id, "independent");
        check_recovery(&mut c, original, false)?;
    }
    Ok(())
}

#[test]
fn broken_active_row_has_no_pending_decisions_and_cannot_free_a_group() -> Result<()> {
    let mut c = database()?;
    let mut running = job("run", 1, 0);
    running.status = "running".into();
    running.instance = "instance".into();
    running.turn = "turn".into();
    running.schedule.group = "build".into();
    store::save(&c, &mut running)?;
    let mut grouped = job("grouped", 2, 2);
    grouped.schedule.group = "build".into();
    store::save(&c, &mut grouped)?;
    store::save(&c, &mut job("free", 3, 0))?;
    c.execute(
        "INSERT INTO tool_grants VALUES ('run',1,'instance','pending',?,?,?)",
        rusqlite::params![now() + 60000, json!({"turn":"turn"}).to_string(), "preview"],
    )?;
    assert_eq!(guard::pending(&c, None)?.len(), 1);
    c.execute("UPDATE works SET body='{' WHERE id='run'", [])?;
    let view = board(&c)?;
    assert_eq!(view["invalidWorks"], json!(["run"]));
    assert_eq!(view["active"], json!([]));
    assert_eq!(view["pending"], json!([]));
    assert_eq!(engine::next_on(&mut c)?.unwrap().id, "free");
    assert!(engine::next_on(&mut c)?.is_none());
    running.status = "done".into();
    store::save(&c, &mut running)?;
    assert_eq!(engine::next_on(&mut c)?.unwrap().id, "grouped");
    Ok(())
}

#[test]
fn database_failure_is_not_an_empty_or_blocked_queue() -> Result<()> {
    let mut c = joined_queue(false)?;
    c.execute("DROP TABLE works", [])?;
    assert!(board(&c).is_err());
    assert!(engine::next_on(&mut c).is_err());
    assert!(store::available(&c, "b").is_err());
    Ok(())
}
