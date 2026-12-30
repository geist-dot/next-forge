use super::*;
mod history;

fn fixture() -> Result<(Connection, Mission)> {
    let c = Connection::open_in_memory()?;
    c.execute_batch(
        "CREATE TABLE events(seq INTEGER PRIMARY KEY,work TEXT,rev INTEGER,at INTEGER,kind TEXT,body TEXT);
         CREATE INDEX feed ON events(work,seq);
         CREATE TABLE mission_log(seq INTEGER PRIMARY KEY,mission TEXT,body TEXT);
         CREATE TABLE works(id TEXT PRIMARY KEY,status TEXT,body TEXT)")?;
    Ok((
        c,
        Mission {
            id: "m".into(),
            lead: "A".into(),
            phase: "working".into(),
            ..Default::default()
        },
    ))
}

fn log(c: &Connection, at: i64, phase: &str, event: &str) -> Result<()> {
    c.execute(
        "INSERT INTO mission_log(mission,body) VALUES('m',?)",
        [json!({"at":at,"phase":phase,"event":event}).to_string()],
    )?;
    Ok(())
}

fn worker(c: &Connection, id: &str, rev: u64) -> Result<Work> {
    let w = Work {
        id: id.into(),
        mission: "m".into(),
        parent: "A".into(),
        rev,
        duty: if id == "A" { "lead" } else { "builder" }.into(),
        instance: format!("i{id}-{rev}"),
        thread: format!("th{id}"),
        turn: format!("tr{id}-{rev}"),
        status: "running".into(),
        ..Default::default()
    };
    c.execute(
        "INSERT OR REPLACE INTO works VALUES(?,?,?)",
        params![id, w.status, serde_json::to_string(&w)?],
    )?;
    Ok(w)
}

fn event(c: &Connection, w: &Work, at: i64, kind: &str, mut v: Value) -> Result<()> {
    for (field, value) in [
        ("instance", &w.instance),
        ("thread", &w.thread),
        ("turn", &w.turn),
    ] {
        if v[field].is_null() {
            v[field] = json!(value);
        }
    }
    c.execute(
        "INSERT INTO events(work,rev,at,kind,body) VALUES(?,?,?,?,?)",
        params![w.id, w.rev, at, kind, v.to_string()],
    )?;
    Ok(())
}

fn start(c: &Connection, w: &Work, at: i64) -> Result<()> {
    event(
        c,
        w,
        at - 3,
        "instance.claimed",
        json!({"phase":"starting"}),
    )?;
    event(c, w, at - 2, "turn.dispatch", json!({"rev":w.rev}))?;
    event(c, w, at - 1, "turn.accepted", json!({}))?;
    event(c, w, at, "turn/started", json!({}))
}

fn ack(c: &Connection, w: &Work, at: i64, request: u64, state: &str) -> Result<()> {
    event(
        c,
        w,
        at,
        "core.response",
        json!({"request":request,"state":state}),
    )
}

fn retry(c: &Connection, w: &Work, at: i64) -> Result<()> {
    event(
        c,
        w,
        at,
        "error",
        json!({"payload":{"willRetry":true,"turnId":w.turn,"threadId":w.thread}}),
    )
}

#[test]
fn t1_retry_only_stops_the_affected_member_until_confirmed_acceptance() -> Result<()> {
    let (c, m) = fixture()?;
    let a = worker(&c, "A", 1)?;
    let b = worker(&c, "B", 1)?;
    let team = [a.id.clone(), b.id.clone()];
    let min = 60_000;
    let z = 1000;
    log(&c, z, "working", "working")?;
    start(&c, &a, z)?;
    ack(&c, &a, z, 1, "created")?;
    retry(&c, &a, z + 4 * min)?;
    start(&c, &b, z + 5 * min)?;
    ack(&c, &b, z + 5 * min, 1, "created")?;
    retry(&c, &a, z + 5 * min)?;
    event(
        &c,
        &a,
        z + 6 * min,
        "core.request_encoded",
        json!({"source":2}),
    )?;
    ack(&c, &a, z + 7 * min, 2, "failed")?;
    event(
        &c,
        &a,
        z + 7 * min + 300,
        "core.request_encoded",
        json!({"source":3}),
    )?;
    ack(&c, &a, z + 8 * min, 3, "created")?;
    ack(&c, &b, z + 9 * min, 1, "completed")?;
    ack(&c, &a, z + 10 * min, 3, "completed")?;
    let at = z + 10 * min;
    let v = timing(&c, &m, &team, at)?;
    assert_eq!(v["members"][0]["activeMs"], 6 * min);
    assert_eq!(v["members"][1]["activeMs"], 4 * min);
    assert_eq!(v["intervals"], json!([[z, z + 4 * min], [z + 5 * min, at]]));
    assert_eq!(effective(&c, &m, &team, at)?, (9 * min, false));
    assert_eq!(threshold(2, 45) - v["activeMs"].as_i64().unwrap(), 11 * min);
    Ok(())
}

#[test]
fn t2_archived_receipts_match_at_both_turns_poll_after_restart_and_replay() -> Result<()> {
    for (rows, first, total) in [
        (history::FIRST, 310_104, 362_547),
        (history::SECOND, 381_191, 497_927),
    ] {
        let (c, m) = fixture()?;
        let mut w = worker(&c, "A", 1)?;
        let team = [w.id.clone()];
        let mut cache = Ledger::default();
        for &(t, rev, kind, key) in rows {
            match kind {
                _ if rev == 0 => log(&c, t, kind, kind)?,
                "turn/started" => {
                    w = worker(&c, "A", rev)?;
                    start(&c, &w, t)?;
                }
                "turn/completed" => {
                    event(&c, &w, t, kind, json!({"payload":{"status":"completed"}}))?
                }
                "sent" => event(&c, &w, t, "core.request_encoded", json!({"source":key}))?,
                "created" | "completed" | "failed" => ack(&c, &w, t, key, kind)?,
                "error" => retry(&c, &w, t)?,
                "item/started" | "item/completed" => event(
                    &c,
                    &w,
                    t,
                    kind,
                    json!({"payload":{"type":"fileChange","id":key.to_string()}}),
                )?,
                _ => panic!("unexpected archive row"),
            }
            if rev != 0 {
                let (active, partial, _) = cache.sample(&c, &m, &team, t, false)?;
                let expected = if rev == 1 { first } else { total };
                assert!(active <= expected);
                if kind == "turn/completed" {
                    assert_eq!((active, partial), (expected, false));
                    assert_eq!(effective(&c, &m, &team, t)?, (expected, false));
                }
            }
        }
        let at = rows.last().unwrap().0;
        let v = cache.sample(&c, &m, &team, at, true)?.2;
        assert_eq!(v["activeMs"], total);
        assert_eq!(v["partial"], false);
        assert_eq!(timing(&c, &m, &team, at)?, v);
    }
    Ok(())
}

#[test]
fn machine_queue_audit_pause_authorization_and_waiting_for_answer() -> Result<()> {
    let (c, m) = fixture()?;
    let a = worker(&c, "A", 1)?;
    let b = worker(&c, "B", 1)?;
    let team = [a.id.clone()];
    log(&c, 10, "working", "working")?;
    start(&c, &b, 30)?;
    ack(&c, &b, 35, 1, "created")?;
    ack(&c, &b, 200, 1, "completed")?;
    start(&c, &a, 100)?;
    event(
        &c,
        &a,
        120,
        "item/started",
        json!({"payload":{"type":"commandExecution","id":"cmd"}}),
    )?;
    event(
        &c,
        &a,
        900_000,
        "item/completed",
        json!({"payload":{"type":"commandExecution","id":"cmd"}}),
    )?;
    assert_eq!(effective(&c, &m, &team, 900_000)?, (0, false));
    ack(&c, &a, 900_000, 1, "created")?;
    log(&c, 900_010, "paused", "paused")?;
    log(&c, 900_040, "working", "resumed")?;
    event(
        &c,
        &a,
        900_030,
        "guard.request",
        json!({"span":1,"reason":"pending"}),
    )?;
    event(&c, &a, 900_050, "guard.decision", json!({"span":1}))?;
    event(
        &c,
        &a,
        900_060,
        "guard.request",
        json!({"span":2,"reason":"policy"}),
    )?;
    event(&c, &a, 900_067, "guard.decision", json!({"span":2}))?;
    log(&c, 900_070, "working", "question")?;
    log(&c, 900_080, "working", "answer")?;
    ack(&c, &a, 900_100, 1, "completed")?;
    assert_eq!(effective(&c, &m, &team, 900_100)?, (50, false));
    Ok(())
}

#[test]
fn independent_writers_can_interleave_across_a_poll_cut_and_retry() -> Result<()> {
    let (c, m) = fixture()?;
    let a = worker(&c, "A", 1)?;
    let team = [a.id.clone()];
    log(&c, 10, "working", "working")?;
    start(&c, &a, 20)?;
    ack(&c, &a, 30, 1, "created")?;
    ack(&c, &a, 120, 1, "completed")?;
    // Buffered RPC output following the core receipt.
    event(
        &c,
        &a,
        88,
        "item/started",
        json!({"payload":{"type":"dynamicToolCall"}}),
    )?;
    event(
        &c,
        &a,
        83,
        "item/completed",
        json!({"payload":{"type":"userMessage"}}),
    )?;
    event(
        &c,
        &a,
        90,
        "item/started",
        json!({"payload":{"type":"commandExecution","id":"x"}}),
    )?;
    event(
        &c,
        &a,
        125,
        "guard.request",
        json!({"span":5,"reason":"policy"}),
    )?;
    event(
        &c,
        &a,
        134,
        "guard.decision",
        json!({"span":5,"state":"granted"}),
    )?;
    // Command completion captured 16 ms before the guard.
    event(
        &c,
        &a,
        118,
        "item/completed",
        json!({"payload":{"type":"commandExecution","id":"x"}}),
    )?;
    ack(&c, &a, 180, 2, "created")?;
    // A late retry cuts off the old action only. The newer request remains live.
    retry(&c, &a, 145)?;
    let mut cache = Ledger::default();
    for (at, expected) in [(110, 80), (130, 90), (170, 90), (205, 115)] {
        let (ms, partial, view) = cache.sample(&c, &m, &team, at, true)?;
        assert_eq!((ms, partial), (expected, false));
        assert_eq!(view, timing(&c, &m, &team, at)?);
    }
    ack(&c, &a, 215, 2, "completed")?;
    event(
        &c,
        &a,
        200,
        "item/started",
        json!({"payload":{"type":"fileChange","id":"f"}}),
    )?;
    event(
        &c,
        &a,
        230,
        "item/completed",
        json!({"payload":{"type":"fileChange","id":"f"}}),
    )?;
    let (ms, partial, v) = cache.sample(&c, &m, &team, 240, true)?;
    assert_eq!((ms, partial), (140, false));
    assert_eq!(v["intervals"], json!([[30, 120], [180, 230]]));
    assert_eq!(v, timing(&c, &m, &team, 240)?);
    Ok(())
}

#[test]
fn true_time_reversal_and_missing_pairs_still_require_review() -> Result<()> {
    for case in ["core", "file", "approval", "missing"] {
        let (c, m) = fixture()?;
        let a = worker(&c, "A", 1)?;
        let team = [a.id.clone()];
        log(&c, 10, "working", "working")?;
        start(&c, &a, 20)?;
        ack(&c, &a, 30, 1, "created")?;
        ack(&c, &a, 40, 1, "completed")?;
        match case {
            "core" => {
                ack(&c, &a, 100, 2, "created")?;
                ack(&c, &a, 95, 2, "completed")?;
            }
            "approval" => {
                event(
                    &c,
                    &a,
                    100,
                    "guard.request",
                    json!({"span":2,"reason":"pending"}),
                )?;
                event(&c, &a, 95, "guard.decision", json!({"span":2}))?;
            }
            "file" => {
                let f = json!({"payload":{"type":"fileChange","id":"b"}});
                event(&c, &a, 100, "item/started", f.clone())?;
                event(&c, &a, 95, "item/completed", f)?;
            }
            _ => ack(&c, &a, 100, 2, "completed")?,
        }
        assert_eq!(effective(&c, &m, &team, 130)?, (10, true), "{case}");
    }
    Ok(())
}

#[test]
fn open_late_and_untrusted_intervals_never_bridge_an_outage() -> Result<()> {
    let (c, m) = fixture()?;
    let a = worker(&c, "A", 1)?;
    let team = [a.id.clone()];
    log(&c, 10, "working", "working")?;
    start(&c, &a, 20)?;
    event(&c, &a, 30, "core.request_encoded", json!({"source":1}))?;
    assert_eq!(effective(&c, &m, &team, 40)?, (0, false));
    ack(&c, &a, 45, 1, "created")?;
    assert_eq!(effective(&c, &m, &team, 55)?, (10, false));
    assert!(effective(&c, &m, &team, 181_000)?.1);
    ack(&c, &a, 181_001, 1, "completed")?;
    assert_eq!(effective(&c, &m, &team, 181_001)?, (180_956, false));
    ack(&c, &a, 181_020, 2, "created")?;
    event(
        &c,
        &a,
        181_030,
        "turn/completed",
        json!({"payload":{"status":"completed"}}),
    )?;
    assert!(effective(&c, &m, &team, 181_030)?.1);
    ack(&c, &a, 181_050, 2, "completed")?;
    assert_eq!(effective(&c, &m, &team, 181_050)?, (180_966, false));
    assert_eq!(effective(&c, &m, &team, 55)?, (10, false));
    let w = worker(&c, "A", 2)?;
    start(&c, &w, 181_110)?;
    ack(&c, &w, 181_120, 1, "created")?;
    event(
        &c,
        &w,
        181_140,
        "core.response",
        json!({"thread":"elsewhere","state":"completed","request":1}),
    )?;
    event(&c, &w, 9_000_000, "work.error", json!({}))?;
    assert_eq!(effective(&c, &m, &team, 9_000_000)?, (180_966, true));
    Ok(())
}
