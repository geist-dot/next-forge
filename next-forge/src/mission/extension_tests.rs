//! Real database, queue, working copy, sealing, scoped tools and decision
//! transactions. Only the model turns are simulated. No host or network.
use super::*;

mod assistance_tests;
mod continuation;
mod queue;
mod structures;
mod timing;

fn setup(mut options: Value) -> Result<String> {
    options["changeScope"] = json!({"files":["result.txt"]});
    setup_with_options(options)
}

fn setup_with_options(mut options: Value) -> Result<String> {
    let dir = env::temp_dir().join(id());
    fs::create_dir(&dir)?;
    TEST_ROOT.set(Some(dir));
    init()?;
    options["cmd"] = json!("mission_new");
    options["op"] = json!(id());
    if options["mode"] == "copy" {
        let source = env::temp_dir().join(id());
        fs::create_dir(&source)?;
        fs::write(source.join("original.txt"), "untouched")?;
        options["project"] = json!(source);
        options["confirm"] = json!(true);
        options["prompt"] = json!("只改 result.txt");
        options["releaseRules"] = json!({"criteria":["结果符合预期","保留原件"],
            "files":[{"path":"result.txt","present":true}]});
    } else {
        options["mode"] = json!("lab");
    }
    required(&execute(&options)?, "id", 100)
}

fn status(mid: &str) -> Result<Value> {
    execute(&json!({"cmd":"mission","action":"status","id":mid}))
}

fn decide(mid: &str, action: &str, mut input: Value) -> Result<Value> {
    input["cmd"] = json!("mission");
    input["action"] = json!(action);
    input["id"] = json!(mid);
    input["epoch"] = status(mid)?["epoch"].clone();
    input["op"] = json!(id());
    execute(&input)
}

fn extend(state: &Value, count: u64) -> Value {
    json!({"cmd":"mission","action":"extend","id":state["id"],"op":id(),"confirm":true,
        "epoch":state["epoch"],"seq":state["candidate"]["seq"],"add":count})
}

fn claim(duty: &str) -> Result<Work> {
    let mut c = store::db()?;
    let mut w = engine::next_on(&mut c)?.context("没有排队工作")?;
    assert_eq!(w.duty, duty);
    assert_eq!(w.status, "starting");
    workspace::prepare(&w)?;
    if w.rev == 1 {
        let thread = id();
        bind_thread(&c, &w, &thread)?;
        w.thread = thread;
    } else {
        assert!(!w.thread.is_empty() && !w.previous.is_empty());
    }
    w.turn = id();
    w.status = "running".into();
    store::save(&c, &mut w)?;
    Ok(w)
}

fn finish_lead(mut w: Work) -> Result<()> {
    fs::write(
        PathBuf::from(&w.path).join("result.txt"),
        format!("r{}", w.rev),
    )?;
    w.digest = text(&workspace::measure(&w)?, "digest").into();
    w.status = "done".into();
    let mut c = store::db()?;
    store::save(&c, &mut w)?;
    tick()?;
    let publishing = engine::next_on(&mut c)?.context("没有封存工作")?;
    assert_eq!(publishing.id, w.id);
    assert_eq!(publishing.status, "publishing");
    engine::run(&publishing)?;
    tick()
}

fn report(mut reviewer: Work, outcome: &str, actual: &str, evidence: &str) -> Result<Value> {
    let context = agent::tool(&reviewer, "forge_mission_context", &id(), &json!({}))?;
    assert!(context.get("reviewFeedback").is_none());
    let checks: Vec<_> = context["criteria"].as_array().unwrap().iter().map(|criterion| {
        json!({"criterion":criterion,"status":outcome,"actual":actual,"evidence":evidence})
    }).collect();
    agent::tool(&reviewer, "forge_verdict", &id(), &json!({"checks":checks}))?;
    reviewer.status = "done".into();
    store::save(&store::db()?, &mut reviewer)?;
    tick()?;
    Ok(json!(checks))
}

fn round(outcome: &str, actual: &str) -> Result<Value> {
    let w = claim("lead")?;
    agent::tool(&w, "forge_mission_context", &id(), &json!({}))?;
    finish_lead(w)?;
    report(claim("review")?, outcome, actual, "result.txt 实测")
}

// Use real submission, incorporation, sealing, review and release so that
// pickup and dispatch check the very same candidate and index.
fn peer_join() -> Result<(Connection, String, Work, [PathBuf; 3])> {
    let mid = setup(json!({"peer":true}))?;
    decide(&mid, "submit", json!({"name":"case.md","text":"case v1"}))?;
    round("pass", "已核对外部样例")?;
    let state = decide(&mid, "pickup", json!({}))?;
    assert_eq!(state["phase"], "delivered");
    assert_eq!(state["candidate"]["verified"], true);
    let c = store::db()?;
    let lead = store::load(&c, text(&state["lead"], "id"))?;
    let sealed = PathBuf::from(&lead.published).join("peer");
    let original = PathBuf::from(text(&state["submission"], "path"));
    let mut first = dispatch::tests::job("first", 0, 0);
    first.status = "done".into();
    store::save(&c, &mut first)?;
    let mut join = dispatch::tests::job("join", 0, 2);
    dispatch::configure(
        &c,
        &mut join,
        &json!({"waits":[
            {"id":first.id,"rev":first.rev},{"id":lead.id,"rev":lead.rev}
        ]}),
        true,
    )?;
    store::save(&c, &mut join)?;
    Ok((
        c,
        mid,
        lead,
        [original, sealed.join("case.md"), sealed.join("PEER.json")],
    ))
}

#[test]
fn second_peer_input_matches_pickup_and_blocks_only_its_join() -> Result<()> {
    let (mut c, mid, lead, paths) = peer_join()?;
    for (i, path) in paths.iter().enumerate() {
        let bytes = fs::read(path)?;
        for missing in [false, true] {
            if missing {
                fs::remove_file(path)?;
            } else {
                let mut changed = bytes.clone();
                changed[0] ^= 1;
                fs::write(path, changed)?;
            }
            assert!(decide(&mid, "pickup", json!({})).is_err());
            let board = crate::call(&json!({"cmd":"board"}))?;
            let row = &board["queue"][0];
            assert_eq!(row["id"], "join");
            assert_eq!(row["blocked"], "invalid_release");
            assert_eq!(row["inputs"][0]["ready"], true);
            assert_eq!(row["inputs"][1]["ready"], false);
            assert_eq!(row["inputs"][1]["detail"], "invalid_attachment");
            assert!(engine::next_on(&mut c)?.is_none());
            if missing {
                assert!(!path.exists(), "核验不能补写丢失的附件");
            }
            let other = format!("independent-{i}-{missing}");
            store::save(&c, &mut dispatch::tests::job(&other, 1000, -2))?;
            assert_eq!(engine::next_on(&mut c)?.unwrap().id, other);
            dispatch::tests::assert_unclaimed(&c, "join")?;
            fs::write(path, &bytes)?;
            assert_eq!(
                dispatch::board(&c)?["queue"][0]["inputs"][1]["detail"],
                "approved"
            );
        }
    }
    let claimed = engine::next_on(&mut c)?.unwrap();
    assert_eq!(claimed.id, "join");
    assert_eq!(claimed.approved_inputs.len(), 1);
    assert_eq!(claimed.approved_inputs[0].approval, lead.approval_seq);
    assert!(engine::next_on(&mut c)?.is_none());
    let count: i64 = c.query_row(
        "SELECT count(*) FROM events WHERE work='join' AND kind='instance.claimed'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(count, 1);
    Ok(())
}

#[test]
fn peer_damage_or_repair_between_preflight_and_claim_invalidates_the_selection() -> Result<()> {
    let (mut c, _, _, paths) = peer_join()?;
    store::save(&c, &mut dispatch::tests::job("low", 1000, -2))?;
    for path in paths {
        let bytes = fs::read(&path)?;
        dispatch::tests::check_queue(&c, &[("join", ""), ("low", "")])?;
        let selected = dispatch::preflight(&c)?.unwrap();
        fs::write(&path, "case v2")?;
        assert!(store::tx_on(&mut c, |db| selected.confirm(db))?.is_none());
        dispatch::tests::check_queue(&c, &[("low", ""), ("join", "invalid_release")])?;
        let fallback = dispatch::preflight(&c)?.unwrap();
        fs::write(&path, &bytes)?;
        assert!(store::tx_on(&mut c, |db| fallback.confirm(db))?.is_none());
        dispatch::tests::assert_unclaimed(&c, "join")?;
        dispatch::tests::assert_unclaimed(&c, "low")?;
    }
    assert_eq!(engine::next_on(&mut c)?.unwrap().id, "join");
    assert_eq!(engine::next_on(&mut c)?.unwrap().id, "low");
    assert!(engine::next_on(&mut c)?.is_none());
    Ok(())
}

#[test]
fn delivered_peer_registration_cannot_be_dropped_or_swapped() -> Result<()> {
    let (mut c, mid, _, _) = peer_join()?;
    let mut changed = load(&c, &mid)?;
    let replacement = peer::submit(&changed, &json!({"name":"case.md","text":"case v1"}))?;
    assert_ne!(changed.submission["version"], replacement["version"]);
    for swap in [true, false] {
        let selected = dispatch::preflight(&c)?.unwrap();
        let tx = c.transaction()?;
        if swap {
            changed.submission = replacement.clone();
        } else {
            changed.peer = false;
            changed.submission = Value::Null;
            changed.incorporated.clear();
        }
        save(&tx, &mut changed)?;
        assert!(selected.confirm(&tx)?.is_none());
        assert!(dispatch::next(&tx)?.is_none());
        assert_eq!(
            dispatch::board(&tx)?["queue"][0]["inputs"][1]["detail"],
            "invalid_approval"
        );
        tx.rollback()?;
    }
    assert_eq!(engine::next_on(&mut c)?.unwrap().id, "join");
    Ok(())
}

#[test]
fn third_rejection_extends_two_to_five_once_and_reuses_copy_thread_and_report() -> Result<()> {
    let mid = setup(json!({"mode":"copy"}))?;
    assert_eq!(status(&mid)?["maxFixes"], 2);
    for n in 1..=2 {
        round("fail", "前两轮的意见")?;
        let state = status(&mid)?;
        assert_eq!(state["fixes"], n);
        assert_eq!(state["phase"], "working");
        assert!(state["extension"].is_null());
    }
    let checks = round("untested", "第三轮的独立核验意见")?;
    let c = store::db()?;
    let blocked = status(&mid)?;
    let before = store::load(&c, text(&blocked["lead"], "id"))?;
    assert_eq!(before.rev, 3);
    assert_eq!(blocked["phase"], "blocked");
    assert_eq!(blocked["extension"]["maxAdd"], 3);
    tick()?;
    assert!(dispatch::next(&c)?.is_none());
    assert!(decide(&mid, "rework", json!({"text":"普通退修"})).is_err());
    assert!(
        decide(
            &mid,
            "approve",
            json!({"confirm":true,"seq":before.candidate_seq})
        )
        .is_err()
    );
    // preview.2 wrote this exact generic stop with no structured detail.
    c.execute(
        "UPDATE mission_log SET body=json_set(body,'$.data.detail',null)
        WHERE seq=(SELECT max(seq) FROM mission_log WHERE mission=?)",
        [&mid],
    )?;
    assert_eq!(status(&mid)?["extension"]["maxAdd"], 3);
    let request = extend(&blocked, 3);
    let receipt = execute(&request)?;
    assert_eq!(receipt["fixes"], 3);
    assert_eq!(receipt["maxFixes"], 5);
    assert_eq!(receipt["added"], 3);
    assert_eq!(receipt["rev"], 4);
    assert_eq!(execute(&request)?, receipt);
    let mut conflict = request.clone();
    conflict["add"] = json!(1);
    assert!(execute(&conflict).is_err());
    assert!(execute(&extend(&blocked, 3)).is_err());
    let state = status(&mid)?;
    assert_eq!(state["phase"], "working");
    assert!(
        state["checks"].is_null() && state["candidate"].is_null() && state["reviewer"].is_null()
    );
    assert!(decide(&mid, "pickup", json!({})).is_err());
    let logs = state["history"].as_array().unwrap();
    let grants: Vec<_> = logs
        .iter()
        .filter(|e| e["event"] == "fixes_extended")
        .collect();
    assert_eq!(grants.len(), 1);
    assert_eq!(
        grants[0]["data"],
        json!({"op":request["op"],"by":"operator",
        "seq":before.candidate_seq,"reviewer":blocked["reviewer"]["id"],
        "fixes":2,"previousMax":2,"add":3,"maxFixes":5})
    );
    assert_eq!(logs.last().unwrap()["data"]["detail"]["event"], "repair");
    let w = claim("lead")?;
    assert_eq!(
        (&w.id, &w.thread, &w.path, &w.previous),
        (&before.id, &before.thread, &before.path, &before.turn)
    );
    assert_eq!(
        (&w.goal, &w.release_rules, &w.change_scope),
        (&before.goal, &before.release_rules, &before.change_scope)
    );
    assert_eq!(w.rev, 4);
    assert_eq!((w.approval_seq, w.candidate_seq), (0, 0));
    assert!(w.published.is_empty() && w.digest.is_empty());
    assert!(w.prompt.contains(&checks.to_string()) && !w.prompt.contains("前两轮"));
    assert_eq!(
        fs::read_to_string(PathBuf::from(&w.path).join("result.txt"))?,
        "r3"
    );
    let context = agent::tool(&w, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(context["reviewFeedback"]["checks"], checks);
    assert!(agent::tool(&w, "forge_mission_extend", &id(), &request).is_err());
    assert!(dispatch::next(&c)?.is_none());
    finish_lead(w)?;
    let next = status(&mid)?;
    assert_eq!(next["phase"], "reviewing");
    assert_ne!(next["candidate"]["seq"], blocked["candidate"]["seq"]);
    assert_ne!(next["reviewer"]["id"], blocked["reviewer"]["id"]);
    assert!(decide(&mid, "pickup", json!({})).is_err());
    report(claim("review")?, "pass", "已复测", "result.txt")?;
    assert_eq!(status(&mid)?["phase"], "delivered");
    assert_eq!(
        decide(&mid, "pickup", json!({}))?["candidate"]["verified"],
        true
    );
    assert_eq!(execute(&request)?, receipt);
    assert!(execute(&extend(&status(&mid)?, 1)).is_err());
    assert!(dispatch::next(&c)?.is_none());
    assert!(!PathBuf::from(before.project).join("result.txt").exists());
    Ok(())
}

#[test]
fn external_owner_continues_with_same_attachment_and_still_must_approve() -> Result<()> {
    let mid = setup(json!({"owner":"external","peer":true,"maxFixes":0}))?;
    let binding = decide(&mid, "bind", json!({}))?;
    let token = &binding["token"];
    decide(
        &mid,
        "submit",
        json!({"token":token,"name":"case.md","text":"唯一版本"}),
    )?;
    round("blocked", "待补证")?;
    let blocked = status(&mid)?;
    let original = blocked["submission"].clone();
    let mut request = extend(&blocked, 2);
    request["token"] = token.clone();
    let file = PathBuf::from(text(&blocked["candidate"], "path"))
        .join("peer")
        .join("case.md");
    fs::write(&file, "内容已变")?;
    assert!(execute(&request).is_err());
    fs::write(&file, "唯一版本")?;
    assert_eq!(execute(&request)?["fixes"], 1);
    assert!(execute(&extend(&blocked, 1)).is_err());
    let renewed = status(&mid)?;
    assert_eq!(renewed["submission"], original);
    assert_eq!(renewed["owner"], "external");
    assert!(
        renewed["history"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["event"] == "fixes_extended" && e["data"]["by"] == "external")
    );
    let w = claim("lead")?;
    let context = agent::tool(&w, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(context["submission"]["text"], "唯一版本");
    finish_lead(w)?;
    let checks = report(claim("review")?, "pass", "核对完整", "文件")?;
    let ready = status(&mid)?;
    assert_eq!(ready["phase"], "ready");
    assert_eq!(ready["candidate"]["submission"], original["sha256"]);
    assert!(execute(&extend(&ready, 1)).is_err());
    assert!(
        decide(
            &mid,
            "approve",
            json!({"token":token,"seq":request["seq"],
        "checks":checks,"confirm":true})
        )
        .is_err()
    );
    assert_eq!(
        decide(
            &mid,
            "approve",
            json!({"token":token,"seq":ready["candidate"]["seq"],
        "checks":checks,"confirm":true})
        )?["phase"],
        "delivered"
    );
    assert_eq!(
        decide(&mid, "pickup", json!({"token":token}))?["candidate"]["verified"],
        true
    );
    Ok(())
}

#[test]
fn invalid_or_stale_extension_never_spends_or_schedules_and_errors_roll_back() -> Result<()> {
    let mid = setup(json!({"maxFixes":0}))?;
    round("fail", "缺少结果")?;
    let c = store::db()?;
    let before = status(&mid)?;
    let request = extend(&before, 1);
    for (field, value) in [
        ("add", json!(0)),
        ("add", json!(-1)),
        ("add", json!(1.5)),
        ("add", json!("3")),
        ("add", json!(6)),
        ("add", json!(u64::MAX)),
        ("add", json!(true)),
        ("seq", json!(99999)),
        ("epoch", json!(1)),
        ("confirm", json!(false)),
        ("confirm", json!("true")),
        ("text", json!("冒充复核意见")),
        ("token", json!("unknown")),
        ("op", json!(" ")),
        ("checks", json!([])),
    ] {
        let mut bad = request.clone();
        bad[field] = value;
        assert!(execute(&bad).is_err(), "{field}");
    }
    for field in ["confirm", "epoch", "add", "seq", "op"] {
        let mut missing = request.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(execute(&missing).is_err(), "{field}");
    }
    for path in [&before["candidate"]["path"], &before["lead"]["path"]] {
        let folder = PathBuf::from(path.as_str().unwrap());
        let file = if path == &before["candidate"]["path"] {
            folder.join("project").join("result.txt")
        } else {
            folder.join("result.txt")
        };
        fs::write(&file, "changed")?;
        assert!(execute(&request).is_err());
        fs::write(&file, "r1")?;
    }
    // A failure after follow and both log entries must roll everything back.
    c.execute_batch(
        "CREATE TRIGGER deny_receipt BEFORE INSERT ON mission_ops
        BEGIN SELECT RAISE(ABORT,'test rollback'); END;",
    )?;
    assert!(
        execute(&request)
            .unwrap_err()
            .to_string()
            .contains("test rollback")
    );
    c.execute_batch("DROP TRIGGER deny_receipt;")?;
    assert_eq!(status(&mid)?, before);
    assert!(dispatch::next(&c)?.is_none());
    decide(&mid, "pause", json!({}))?;
    assert!(execute(&extend(&status(&mid)?, 1)).is_err());
    decide(&mid, "resume", json!({}))?;
    assert!(execute(&request).is_err());
    assert_eq!(execute(&extend(&status(&mid)?, 1))?["maxFixes"], 1);
    round("fail", "仍不能交付")?;
    let again = status(&mid)?;
    assert_eq!(again["fixes"], 1);
    assert_eq!(again["extension"]["maxAdd"], 4);
    assert!(execute(&extend(&again, 5)).is_err());
    execute(&extend(&again, 4))?;
    for used in 3..=5 {
        round("fail", "复测仍失败")?;
        assert_eq!(status(&mid)?["fixes"], used);
    }
    round("fail", "最后一轮失败")?;
    let last = status(&mid)?;
    assert_eq!(last["phase"], "blocked");
    assert_eq!(last["extension"]["maxAdd"], 0);
    assert!(execute(&extend(&last, 1)).is_err());
    assert!(dispatch::next(&c)?.is_none());
    Ok(())
}

#[test]
fn peer_and_revoked_owner_cannot_extend_or_replay_owner_receipts() -> Result<()> {
    let mid = setup(json!({"maxFixes":0,"peer":true}))?;
    let peer = decide(&mid, "bind", json!({}))?;
    decide(
        &mid,
        "submit",
        json!({"token":peer["token"],"name":"peer.txt","text":"input"}),
    )?;
    round("fail", "意见")?;
    let mut request = extend(&status(&mid)?, 1);
    request["token"] = peer["token"].clone();
    assert!(execute(&request).is_err());
    assert!(decide(&mid, "status", json!({"token":peer["token"]}))?["extension"].is_null());
    decide(&mid, "pause", json!({}))?;
    decide(&mid, "handoff", json!({"confirm":true}))?;
    let owner = decide(&mid, "bind", json!({}))?;
    decide(&mid, "resume", json!({"token":owner["token"]}))?;
    let current = status(&mid)?;
    request["epoch"] = current["epoch"].clone();
    assert!(execute(&request).is_err());
    request["token"] = owner["token"].clone();
    execute(&request)?;
    decide(&mid, "revoke", json!({}))?;
    assert!(execute(&request).is_err());
    assert!(dispatch::next(&store::db()?)?.is_none());
    decide(&mid, "resume", json!({}))?;
    assert_eq!(claim("lead")?.rev, 2);
    Ok(())
}

#[test]
fn ordinary_blocks_missing_or_mismatched_reviews_and_other_phases_stay_closed() -> Result<()> {
    let mid = setup(json!({"maxFixes":0,"held":true}))?;
    assert!(execute(&extend(&status(&mid)?, 1)).is_err());
    decide(&mid, "start", json!({}))?;
    let w = claim("lead")?;
    agent::tool(
        &w,
        "forge_message",
        &id(),
        &json!({"needsAnswer":true,"text":"待确认"}),
    )?;
    store::edit(&w.id, w.rev, |_, work| {
        work.status = "done".into();
        Ok(())
    })?;
    tick()?;
    assert!(execute(&extend(&status(&mid)?, 1)).is_err());
    decide(&mid, "answer", json!({"text":"照原要求"}))?;
    round("fail", "不通过")?;
    let c = store::db()?;
    let m = load(&c, &mid)?;
    let w = store::load(&c, &m.lead)?;
    assert_eq!(extension::offer(&c, &m, &w)["maxAdd"], 5);
    for key in [
        "needs_answer",
        "review",
        "phase",
        "reason",
        "verdict",
        "limit",
        "reviewer",
        "basis",
    ] {
        let mut broken = m.clone();
        match key {
            "needs_answer" => broken.needs_answer = true,
            "review" => broken.review = false,
            "phase" => broken.phase = "ready".into(),
            "reason" => broken.reason = "证据已变化".into(),
            "verdict" => broken.verdict[0]["actual"] = json!("伪造"),
            "limit" => broken.limit = 1,
            "reviewer" => broken.reviewer = w.id.clone(),
            _ => broken.basis.clear(),
        }
        assert!(extension::offer(&c, &broken, &w).is_null(), "{key}");
    }
    let q = extend(&status(&mid)?, 1);
    for sql in [
        "UPDATE works SET body=json_set(body,'$.status','unknown') WHERE json_extract(body,'$.duty')='review'",
        "UPDATE works SET body=json_set(body,'$.thread','changed') WHERE json_extract(body,'$.duty')='lead'",
        "UPDATE mission_log SET body=json_set(body,'$.data.seq',12345) WHERE json_extract(body,'$.event')='review_report'",
        "DELETE FROM mission_log WHERE json_extract(body,'$.event')='review_report'",
    ] {
        let tx = c.unchecked_transaction()?;
        tx.execute(sql, [])?;
        assert!(extension::prepare(&tx, &m, &q).is_err(), "{sql}");
        tx.rollback()?;
    }
    decide(&mid, "cancel", json!({}))?;
    assert!(execute(&extend(&status(&mid)?, 1)).is_err());
    assert!(dispatch::next(&c)?.is_none());
    Ok(())
}

#[test]
fn long_report_remains_complete_even_after_new_messages_displace_the_history() -> Result<()> {
    let criteria: Vec<_> = (1..=16).map(|n| format!("条件 {n}")).collect();
    let mid = setup(json!({"maxFixes":0,"releaseRules":{"criteria":criteria}}))?;
    finish_lead(claim("lead")?)?;
    let checks = report(
        claim("review")?,
        "fail",
        &"甲".repeat(670),
        &"乙".repeat(670),
    )?;
    assert!(checks.to_string().len() > 58000);
    let c = store::db()?;
    let m = load(&c, &mid)?;
    for _ in 0..101 {
        log(&c, &m, "message", json!({"text":"不替代复核意见"}))?;
    }
    execute(&extend(&status(&mid)?, 1))?;
    let current = load(&c, &mid)?;
    for _ in 0..25 {
        log(&c, &current, "message", json!({"text":"新留言"}))?;
    }
    let w = claim("lead")?;
    assert!(w.prompt.contains("reviewFeedback") && !w.prompt.contains("截断"));
    let context = agent::tool(&w, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(context["reviewFeedback"]["checks"], checks);
    assert!(!context["history"].to_string().contains("乙"));
    Ok(())
}

#[test]
fn file_check_exhaustion_has_the_same_reason_but_no_independent_review() -> Result<()> {
    let mid = setup(json!({"maxFixes":0,"releaseRules":{
        "criteria":["缺少必需文件"],"files":[{"path":"missing.txt","present":true}]
    }}))?;
    finish_lead(claim("lead")?)?;
    let blocked = status(&mid)?;
    assert_eq!(blocked["phase"], "blocked");
    assert_eq!(blocked["reason"], extension::EXHAUSTED);
    assert!(blocked["extension"].is_null());
    let w = store::load(&store::db()?, text(&blocked["lead"], "id"))?;
    let mut request = extend(&blocked, 1);
    request["seq"] = json!(w.candidate_seq);
    assert!(execute(&request).is_err());
    assert_eq!(status(&mid)?, blocked);
    assert!(dispatch::next(&store::db()?)?.is_none());
    Ok(())
}

#[test]
fn manual_acceptance_keeps_ordinary_rework_without_an_extension() -> Result<()> {
    let mid = setup(json!({"review":false,"maxFixes":1}))?;
    finish_lead(claim("lead")?)?;
    let state = status(&mid)?;
    assert_eq!(state["phase"], "ready");
    assert!(execute(&extend(&state, 1)).is_err());
    decide(&mid, "rework", json!({"text":"人工退修说明"}))?;
    let next = claim("lead")?;
    assert!(next.prompt.contains("人工退修说明"));
    finish_lead(next)?;
    let ready = status(&mid)?;
    assert_eq!(ready["fixes"], 1);
    assert_eq!(ready["phase"], "ready");
    assert!(ready["extension"].is_null());
    assert!(execute(&extend(&ready, 1)).is_err());
    assert!(decide(&mid, "rework", json!({"text":"超限"})).is_err());
    assert_eq!(
        decide(
            &mid,
            "approve",
            json!({"confirm":true,"seq":ready["candidate"]["seq"],
        "checks":[{"status":"pass","actual":"核验通过","evidence":"文件"}]})
        )?["phase"],
        "delivered"
    );
    Ok(())
}

#[test]
fn simultaneous_local_and_external_decisions_have_one_winner() -> Result<()> {
    let mid = setup(json!({"maxFixes":0,"owner":"external"}))?;
    let binding = decide(&mid, "bind", json!({}))?;
    round("fail", "复核意见")?;
    let state = status(&mid)?;
    let local = extend(&state, 3);
    let mut external = extend(&state, 2);
    external["token"] = binding["token"].clone();
    let path = root();
    let gate = std::sync::Barrier::new(3);
    let run = |request: &Value| {
        TEST_ROOT.set(Some(path.clone()));
        gate.wait();
        execute(request)
    };
    let (a, b) = std::thread::scope(|s| {
        let a = s.spawn(|| run(&local));
        let b = s.spawn(|| run(&external));
        gate.wait();
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_ne!(a.is_ok(), b.is_ok());
    let winner = if a.is_ok() { &local } else { &external };
    assert_eq!(execute(winner)?, a.or(b)?);
    let result = status(&mid)?;
    assert_eq!(result["fixes"], 1);
    assert_eq!(result["maxFixes"], winner["add"]);
    assert_eq!(claim("lead")?.rev, 2);
    assert!(dispatch::next(&store::db()?)?.is_none());
    Ok(())
}
