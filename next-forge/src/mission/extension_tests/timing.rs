use super::*;

fn snapshot(mid: &str) -> Result<Value> {
    call(&json!({"cmd":"mission","action":"timing","id":mid}))
}

fn event(c: &Connection, work: &str, rev: u64, at: i64, kind: &str, body: Value) -> Result<()> {
    c.execute(
        "INSERT INTO events(work,rev,at,kind,body) VALUES(?,?,?,?,?)",
        params![work, rev, at, kind, body.to_string()],
    )?;
    Ok(())
}

fn span(c: &Connection, work: &str, at: i64) -> Result<()> {
    event(
        c,
        work,
        1,
        at,
        "instance.claimed",
        json!({"instance":"i","phase":"starting"}),
    )?;
    event(
        c,
        work,
        1,
        at + 1,
        "turn.dispatch",
        json!({"instance":"i","thread":"t","rev":1}),
    )?;
    event(
        c,
        work,
        1,
        at + 2,
        "turn.accepted",
        json!({"thread":"t","turn":"u"}),
    )?;
    let entry = json!({"instance":"i","thread":"t","turn":"u"});
    event(c, work, 1, at + 5, "turn/started", entry.clone())?;
    let mut notice = entry.clone();
    notice["payload"] =
        json!({"willRetry":true,"turnId":"u","error":{"message":"private-connection-detail"}});
    event(c, work, 1, at + 6, "error", notice.clone())?;
    notice["payload"]["willRetry"] = json!(false);
    event(c, work, 1, at + 7, "error", notice)?;
    event(c, work, 1, at + 25, "turn/completed", entry)?;
    event(c, work, 1, at + 30, "work.end", json!({"status":"done"}))
}

fn log_at(c: &Connection, mid: &str, at: i64, phase: &str, kind: &str, data: Value) -> Result<()> {
    c.execute(
        "INSERT INTO mission_log(mission,body) VALUES(?,?)",
        params![
            mid,
            json!({"at":at,"phase":phase,"event":kind,"epoch":1,"data":data}).to_string()
        ],
    )?;
    Ok(())
}

fn reset_clock(c: &Connection, mid: &str) -> Result<()> {
    c.execute(
        "UPDATE mission_log SET body=json_set(body,'$.at',1000) WHERE mission=?",
        [mid],
    )?;
    Ok(())
}

#[test]
fn timing_partitions_parallel_work_and_counts_only_structured_retries() -> Result<()> {
    let mid = setup(json!({"structure":"small"}))?;
    let c = store::db()?;
    let mut m = load(&c, &mid)?;
    let inspector = m.supervision.as_ref().unwrap().inspector.clone();
    reset_clock(&c, &mid)?;
    span(&c, &m.lead, 1010)?;
    span(&c, &inspector, 1020)?;
    for _ in 0..109 {
        log_at(
            &c,
            &mid,
            1030,
            "working",
            "progress",
            json!({"text":"private-connection-detail"}),
        )?;
    }
    log_at(&c, &mid, 1060, "verifying", "verifying", Value::Null)?;
    log_at(&c, &mid, 1067, "ready", "ready", Value::Null)?;
    log_at(&c, &mid, 1090, "delivered", "delivered", Value::Null)?;
    log_at(&c, &mid, 2000, "delivered", "revoked", Value::Null)?;
    m.phase = "delivered".into();
    save(&c, &mut m)?;
    let t = snapshot(&mid)?;
    assert_eq!(t["elapsedMs"], 90);
    assert_eq!(t["partial"], false, "{t}");
    assert_eq!(t["turns"], 2);
    assert_eq!(t["retryNotices"], 2);
    assert_eq!(t["roles"]["inspector"]["runMs"], 20);
    assert_eq!(t["roles"]["lead"]["runMs"], 20);
    assert_eq!(t["exclusiveMs"]["running"], 30);
    assert_eq!(t["exclusiveMs"]["queued"], 10);
    assert_eq!(t["exclusiveMs"]["verifying"], 7);
    assert_eq!(t["exclusiveMs"]["ready"], 23);
    assert_eq!(
        t["exclusiveMs"]
            .as_object()
            .unwrap()
            .values()
            .map(|v| v.as_i64().unwrap())
            .sum::<i64>(),
        90
    );
    assert!(!t.to_string().contains("private-connection-detail"));
    Ok(())
}

#[test]
fn request_stream_and_tool_intervals_share_a_single_execution_clock() -> Result<()> {
    let mid = setup(json!({"structure":"small"}))?;
    let c = store::db()?;
    reset_clock(&c, &mid)?;
    let mut m = load(&c, &mid)?;
    let inspector = &m.supervision.as_ref().unwrap().inspector;
    span(&c, &m.lead, 1000)?;
    span(&c, inspector, 1000)?;
    let signal = |work: &str, at: i64, k: &str, mut body: Value| -> Result<()> {
        body["instance"] = json!("i");
        body["thread"] = json!("t");
        body["turn"] = json!("u");
        body["sourceTime"] = json!(at);
        event(&c, work, 1, at, k, body)
    };
    signal(&m.lead, 1005, "core.request_encoded", json!({"source":3}))?;
    signal(
        &m.lead,
        1006,
        "core.response",
        json!({"request":3,"state":"created"}),
    )?;
    signal(
        &m.lead,
        1015,
        "core.response",
        json!({"request":3,"state":"failed"}),
    )?;
    signal(&m.lead, 1016, "core.request_encoded", json!({"source":10}))?;
    signal(
        &m.lead,
        1019,
        "core.stream_returned",
        json!({"request":10,"ok":false}),
    )?;
    signal(&m.lead, 1021, "core.request_encoded", json!({"source":12}))?;
    signal(
        &m.lead,
        1024,
        "core.response",
        json!({"request":12,"state":"completed"}),
    )?;
    signal(inspector, 1007, "core.request_encoded", json!({"source":3}))?;
    signal(
        inspector,
        1010,
        "core.dispatched",
        json!({"span":11,"source":11,"call":"private-id"}),
    )?;
    signal(
        inspector,
        1014,
        "core.dispatched",
        json!({"span":12,"source":12,"call":"inner"}),
    )?;
    signal(
        inspector,
        1017,
        "core.response",
        json!({"request":3,"state":"failed"}),
    )?;
    signal(
        inspector,
        1018,
        "core.result",
        json!({"span":12,"call":"inner"}),
    )?;
    signal(
        inspector,
        1020,
        "core.result",
        json!({"span":11,"call":"private-id"}),
    )?;
    log_at(&c, &mid, 1040, "delivered", "delivered", Value::Null)?;
    m.phase = "delivered".into();
    save(&c, &mut m)?;
    let t = snapshot(&mid)?;
    assert_eq!(
        t["executionMs"],
        json!({"requestOnly":8,"toolOnly":1,"overlap":9,"other":2})
    );
    assert_eq!(t["failedRequestCoverageMs"], 14);
    assert_eq!(t["trace"]["requests"], 4);
    assert_eq!(t["trace"]["streamFailed"], 1);
    assert_eq!(t["trace"]["responseFailed"], 2);
    assert_eq!(t["trace"]["returned"], 2);
    assert_eq!(t["retryNotices"], 2);
    assert_eq!(t["trace"]["gaps"], false);
    assert!(!t.to_string().contains("private-id"));
    // A duplicate terminal record is ambiguous. Never count it twice.
    signal(
        &m.lead,
        1024,
        "core.response",
        json!({"request":12,"state":"failed"}),
    )?;
    let d = snapshot(&mid)?;
    assert_eq!(d["trace"]["gaps"], true);
    assert_eq!(d["trace"]["responseFailed"], 2);
    assert_eq!(d["failedRequestCoverageMs"], 14);
    assert_eq!(d["executionMs"]["other"], 5);
    Ok(())
}

#[test]
fn held_paused_and_unassigned_slots_do_not_inflate_queue_time() -> Result<()> {
    let mid = setup(json!({"structure":"full","held":true}))?;
    let c = store::db()?;
    let mut m = load(&c, &mid)?;
    reset_clock(&c, &mid)?;
    let now = snapshot(&mid)?;
    assert_eq!(now["exclusiveMs"]["held"], now["elapsedMs"]);
    assert!(now["roles"].get("lead").is_none() && now["roles"].get("review").is_none());
    log_at(&c, &mid, 1010, "working", "working", Value::Null)?;
    log_at(&c, &mid, 1015, "paused", "paused", Value::Null)?;
    log_at(&c, &mid, 1100, "working", "resumed", Value::Null)?;
    let key = &m.supervision.as_ref().unwrap().controller;
    span(&c, key, 1105)?;
    log_at(&c, &mid, 1140, "cancelled", "cancelled", Value::Null)?;
    m.phase = "cancelled".into();
    save(&c, &mut m)?;
    let t = snapshot(&mid)?;
    assert_eq!(t["exclusiveMs"]["paused"], 85);
    assert_eq!(t["exclusiveMs"]["held"], 10);
    assert_eq!(t["exclusiveMs"]["queued"], 10);
    assert_eq!(t["roles"]["controller"]["queuedMs"], 10);
    assert_eq!(t["exclusiveMs"]["running"], 20);
    assert_eq!(t["elapsedMs"], 140);
    Ok(())
}

#[test]
fn timing_never_follows_foreign_work_or_unbound_retry_messages() -> Result<()> {
    let mid = setup(json!({"structure":"small"}))?;
    let c = store::db()?;
    reset_clock(&c, &mid)?;
    let m = load(&c, &mid)?;
    let w = &m.lead;
    span(&c, w, 1000)?;
    let foreign = store::load(&c, &m.supervision.as_ref().unwrap().inspector)?;
    let mut changed = foreign.clone();
    changed.mission = id();
    store::save(&c, &mut changed)?;
    span(&c, &foreign.id, 1001)?;
    c.execute("UPDATE events SET body=json_set(body,'$.payload.turnId','wrong') WHERE work=? AND kind='error'",[w])?;
    let t = snapshot(&mid)?;
    assert_eq!(t["partial"], true);
    assert_eq!(t["turns"], 1);
    assert_eq!(t["retryNotices"], 0);
    assert!(!t.to_string().contains(&foreign.id));
    c.execute("UPDATE events SET body=json_set(body,'$.instance','different') WHERE work=? AND kind='turn/completed'",[w])?;
    let t = snapshot(&mid)?;
    assert_eq!(t["exclusiveMs"]["running"], 0);
    assert_eq!(t["partial"], true);
    Ok(())
}

#[test]
fn timing_is_a_non_mutating_owner_read_even_for_a_live_mission() -> Result<()> {
    let mid = setup(json!({"owner":"external","structure":"full"}))?;
    let token = decide(&mid, "bind", json!({}))?["token"].clone();
    let c = store::db()?;
    let q = json!({"cmd":"mission","action":"timing","id":mid,"token":token});
    let counts = || {
        c.query_row("SELECT (SELECT count(*) FROM mission_log),(SELECT count(*) FROM mission_ops),(SELECT count(*) FROM events),body FROM missions WHERE id=?",[&mid],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,String>(3)?)))
    };
    let before = counts()?;
    let v = call(&q)?;
    assert_eq!(v["phase"], "working");
    assert_eq!(v["turns"], 0);
    assert_eq!(before, counts()?);
    assert!(!v.to_string().contains(token.as_str().unwrap()));
    assert!(!root().join("engine.lock").exists());
    let mut mixed = q.clone();
    mixed["op"] = json!(id());
    assert!(call(&mixed).is_err());
    decide(&mid, "revoke", json!({}))?;
    assert!(call(&q).is_err());
    Ok(())
}

#[test]
fn repeated_notifications_do_not_repeat_the_wait_or_continue_across_turns() -> Result<()> {
    let mid = setup(json!({}))?;
    let c = store::db()?;
    reset_clock(&c, &mid)?;
    let mut m = load(&c, &mid)?;
    let w = &m.lead;
    span(&c, w, 1010)?;
    c.execute("UPDATE events SET body=json_set(body,'$.payload.willRetry',json('true')) WHERE work=? AND kind='error'",[w])?;
    for (kind, at) in [("core.request_encoded", 1025), ("core.response", 1032)] {
        event(
            &c,
            w,
            1,
            at,
            kind,
            json!({"instance":"i","thread":"t","turn":"u",
            "sourceTime":at,"source":8,"request":8,"state":"completed"}),
        )?;
    }
    log_at(&c, &mid, 1050, "delivered", "delivered", Value::Null)?;
    m.phase = "delivered".into();
    save(&c, &mut m)?;
    let t = snapshot(&mid)?;
    assert_eq!(t["retryNotices"], 2);
    assert_eq!(t["trace"]["noticesWithNextRequest"], 2);
    assert_eq!(t["trace"]["nextRequests"], 1);
    assert_eq!(t["noticeToNextRequestCoverageMs"], 9);
    assert_eq!(t["executionMs"]["requestOnly"], 7);
    c.execute("UPDATE events SET body=json_set(body,'$.turn','another') WHERE work=? AND kind LIKE 'core.%'",[&m.lead])?;
    let t = snapshot(&mid)?;
    assert_eq!(t["retryNotices"], 2);
    assert_eq!(t["trace"]["gaps"], true);
    assert_eq!(t["trace"]["nextRequests"], 0);
    assert_eq!(t["noticeToNextRequestCoverageMs"], 0);
    Ok(())
}

#[test]
fn an_interrupted_turn_without_completion_never_runs_to_the_present() -> Result<()> {
    let mid = setup(json!({}))?;
    let c = store::db()?;
    reset_clock(&c, &mid)?;
    let m = load(&c, &mid)?;
    let mut w = store::load(&c, &m.lead)?;
    span(&c, &w.id, 1010)?;
    c.execute(
        "DELETE FROM events WHERE work=? AND kind IN ('work.end','turn/completed')",
        [&w.id],
    )?;
    w.status = "running".into();
    w.instance = "i".into();
    w.turn = "u".into();
    w.thread = "t".into();
    store::save(&c, &mut w)?;
    let t = snapshot(&mid)?;
    assert_eq!(t["timeline"][0]["live"], true);
    assert_eq!(
        t["exclusiveMs"]["running"],
        t["asOf"].as_i64().unwrap() - 1015
    );
    w.status = "unknown".into();
    store::save(&c, &mut w)?;
    let t = snapshot(&mid)?;
    assert_eq!(t["partial"], true);
    assert_eq!(t["timeline"][0]["live"], false);
    assert!(t["timeline"][0]["runMs"].is_null());
    assert_eq!(t["exclusiveMs"]["running"], 0);
    Ok(())
}

#[test]
fn waiting_for_an_answer_excludes_pauses_and_post_answer_scheduling() -> Result<()> {
    let mid = setup(json!({}))?;
    let c = store::db()?;
    reset_clock(&c, &mid)?;
    let mut m = load(&c, &mid)?;
    span(&c, &m.lead, 1000)?;
    log_at(&c, &mid, 1010, "working", "question", json!({"rev":1}))?;
    log_at(
        &c,
        &mid,
        1040,
        "blocked",
        "blocked",
        json!({"detail":{"needsAnswer":true}}),
    )?;
    log_at(&c, &mid, 1044, "paused", "paused", Value::Null)?;
    log_at(&c, &mid, 1100, "blocked", "resumed", Value::Null)?;
    log_at(
        &c,
        &mid,
        1103,
        "blocked",
        "answer",
        json!({"request":1,"rev":2}),
    )?;
    log_at(&c, &mid, 1110, "working", "working", Value::Null)?;
    log_at(&c, &mid, 1120, "cancelled", "cancelled", Value::Null)?;
    m.phase = "cancelled".into();
    save(&c, &mut m)?;
    let t = snapshot(&mid)?;
    assert_eq!(t["questions"][0]["afterTurnMs"], 15, "{t}");
    assert_eq!(t["questions"][0]["decisionMs"], 7);
    assert_eq!(t["exclusiveMs"]["decision"], 7);
    assert_eq!(t["exclusiveMs"]["paused"], 56);
    Ok(())
}
