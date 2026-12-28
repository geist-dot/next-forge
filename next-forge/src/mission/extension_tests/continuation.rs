//! Follow a decision through the queue, an unsuccessful start and a later
//! recovery. Only drive prepare: an unexpected success must never run a model.
use super::*;

mod dispatch_recovery;

fn fail_before_dispatch(mid: &str, rev: u64) -> Result<Work> {
    let mut c = store::db()?;
    let queued = engine::next_on(&mut c)?.context("缺少接续工作")?;
    assert_eq!(queued.rev, rev);
    assert_eq!(queued.duty, "lead");
    assert!(!queued.sent && queued.digest.is_empty());
    let error = workspace::prepare(&queued).expect_err("接续接受了被替换的施工成果");
    assert!(format!("{error:#}").contains("副本"), "{error:#}");
    assert!(!queued.dir().join(format!("start-{rev}.json")).exists());
    engine::break_run(&queued, &error.to_string())?;
    tick()?;
    let state = status(mid)?;
    assert_eq!(state["phase"], "blocked");
    assert_eq!(state["lead"]["status"], "failed");
    assert!(dispatch::next(&c)?.is_none());
    Ok(queued)
}

fn require_rejection(mid: &str, q: &Value) -> Result<()> {
    let before = status(mid)?;
    let rejected = execute(q);
    assert!(rejected.is_err(), "未恢复原成果却受理了退修 {rejected:?}");
    let c = store::db()?;
    assert_eq!(status(mid)?, before);
    assert!(prior(&c, text(q, "op"), &hash(q.to_string()))?.is_none());
    assert!(dispatch::next(&c)?.is_none());
    Ok(())
}

fn rework(mid: &str) -> Result<Value> {
    Ok(json!({"cmd":"mission","id":mid,"action":"rework","op":id(),
        "epoch":status(mid)?["epoch"],"text":"现场已恢复，按原答复接续"}))
}

fn legacy_follow(mid: &str) -> Result<()> {
    let c = store::db()?;
    let m = load(&c, mid)?;
    let w = store::load(&c, &m.lead)?;
    assert_eq!(c.execute(
        "UPDATE events SET body=json_remove(body,'$.inputDigest')
         WHERE work=? AND rev=? AND kind='work.follow' AND length(json_extract(body,'$.inputDigest'))>0",
        params![w.id,w.rev],
    )?,1);
    Ok(())
}

fn review_follow(extended: bool, legacy: bool) -> Result<()> {
    let mid = setup_with_options(json!({"mode":"copy","maxFixes":if extended {0} else {2}}))?;
    let checks = round("fail", "导出旧版输入失败")?;
    if extended {
        let q = extend(&status(&mid)?, 2);
        let receipt = execute(&q)?;
        assert_eq!(receipt, execute(&q)?);
    }
    let state = status(&mid)?;
    assert_eq!(state["fixes"], 1);
    assert_eq!(state["lead"]["status"], "queued");
    if legacy {
        legacy_follow(&mid)?;
    }
    let path = PathBuf::from(text(&state["lead"], "path")).join("result.txt");
    let original = fs::read(&path)?;
    fs::write(&path, "排队后替换")?;
    fail_before_dispatch(&mid, 2)?;
    let q = rework(&mid)?;
    require_rejection(&mid, &q)?;
    fs::write(&path, original)?;
    let receipt = execute(&q)?;
    assert_eq!(receipt, execute(&q)?);
    assert_eq!(receipt["fixes"], 2);
    let next = claim("lead")?;
    assert_eq!(next.rev, 3);
    let ctx = agent::tool(&next, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["reviewFeedback"]["checks"], checks);
    assert_eq!(ctx["controllerAnswer"]["text"], q["text"]);
    assert!(dispatch::next(&store::db()?)?.is_none());
    finish_lead(next)?;
    report(claim("review")?, "pass", "已修复", "重新导出")?;
    assert_eq!(status(&mid)?["phase"], "delivered");
    Ok(())
}

#[test]
fn autonomous_repair_checks_the_previous_output_at_start() -> Result<()> {
    review_follow(false, false)
}

#[test]
fn extended_repair_checks_the_previous_output_at_start() -> Result<()> {
    review_follow(true, false)
}

#[test]
fn older_queued_repair_uses_its_sealing_digest() -> Result<()> {
    review_follow(false, true)
}

const ANSWER: &str = "沿用附件 A 的旧版输入，保留字段 17";

fn queued_answer() -> Result<(String, Value, PathBuf, Value)> {
    let mid = setup(json!({"owner":"external","mode":"copy","peer":true,"maxFixes":2}))?;
    let token = decide(&mid, "bind", json!({}))?["token"].clone();
    decide(
        &mid,
        "submit",
        json!({"token":token,"name":"case.md","text":"附件 A"}),
    )?;
    let mut w = claim("lead")?;
    w.sent = true;
    store::save(&store::db()?, &mut w)?;
    agent::tool(&w, "forge_mission_context", &id(), &json!({}))?;
    agent::tool(
        &w,
        "forge_message",
        &id(),
        &json!({"needsAnswer":true,"text":"保留哪个字段？"}),
    )?;
    let path = PathBuf::from(&w.path).join("result.txt");
    fs::write(&path, "独立成果")?;
    engine::measure(&w, false)?;
    store::edit(&w.id, w.rev, |_, work| {
        work.status = "done".into();
        Ok(())
    })?;
    tick()?;
    let answer = json!({"cmd":"mission","action":"answer","id":mid,"token":token,
        "op":id(),"epoch":status(&mid)?["epoch"],"text":ANSWER});
    let receipt = execute(&answer)?;
    assert_eq!(receipt["fixes"], 0);
    Ok((mid, token, path, answer))
}

fn interrupted_answer() -> Result<(String, Value, PathBuf, Value)> {
    let (mid, token, path, answer) = queued_answer()?;
    let receipt = execute(&answer)?;
    fs::write(&path, "排队后替换")?;
    fail_before_dispatch(&mid, 2)?;
    assert_eq!(execute(&answer)?, receipt);
    Ok((mid, token, path, answer))
}

fn replace_after_failure(legacy: bool) -> Result<()> {
    let (mid, token, path, _) = interrupted_answer()?;
    require_rejection(&mid, &rework(&mid)?)?;
    if legacy {
        legacy_follow(&mid)?;
        // Model a previous answer to an old, unmeasured copy. The decision
        // log survives even when submit clears the active answer.
        let c = store::db()?;
        assert_eq!(
            c.execute(
                "DELETE FROM events WHERE work=? AND rev=1 AND kind='files.measured'",
                [load(&c, &mid)?.lead]
            )?,
            1
        );
    }
    decide(&mid, "pause", json!({}))?;
    decide(
        &mid,
        "submit",
        json!({"token":token,"name":"case.md","text":"附件 B"}),
    )?;
    decide(&mid, "resume", json!({}))?;
    tick()?;
    let state = status(&mid)?;
    assert_eq!(state["phase"], "blocked");
    assert_eq!(state["fixes"], 1);
    let mut q = rework(&mid)?;
    q["text"] = json!("改用 B 的输入");
    require_rejection(&mid, &q)?;
    fs::write(&path, "独立成果")?;
    let receipt = execute(&q)?;
    assert_eq!(receipt["fixes"], 2);
    assert_eq!(execute(&q)?, receipt);
    let next = claim("lead")?;
    assert_eq!(next.rev, 3);
    let ctx = agent::tool(&next, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["submission"]["text"], "附件 B");
    assert_eq!(ctx["controllerAnswer"]["text"], q["text"]);
    assert!(!ctx["controllerAnswer"].to_string().contains(ANSWER));
    assert!(!next.prompt.contains(ANSWER));
    assert!(dispatch::next(&store::db()?)?.is_none());
    Ok(())
}

#[test]
fn replacing_a_after_failed_start_does_not_clear_copy_protection() -> Result<()> {
    replace_after_failure(false)
}

#[test]
fn older_replaced_decision_protects_only_the_copy() -> Result<()> {
    replace_after_failure(true)
}

#[test]
fn recovery_keeps_the_undispatched_answer_beyond_the_mail_window() -> Result<()> {
    let (mid, token, path, answer) = interrupted_answer()?;
    fs::write(&path, "独立成果")?;
    let mut q = rework(&mid)?;
    q["token"] = token;
    let receipt = execute(&q)?;
    assert_eq!(receipt["fixes"], 1);
    for n in 0..26 {
        decide(&mid, "post", json!({"text":format!("普通留言 {n}")}))?;
    }
    assert_eq!(execute(&q)?, receipt);
    let next = claim("lead")?;
    let ctx = agent::tool(&next, "forge_mission_context", &id(), &json!({}))?;
    assert!(!ctx["history"].to_string().contains(ANSWER));
    assert_eq!(ctx["controllerAnswer"]["text"], q["text"]);
    assert!(ctx.to_string().contains(ANSWER), "原答复未送达施工上下文");
    let previous = &ctx["controllerAnswer"]["previous"];
    assert_eq!(previous[0]["text"], ANSWER);
    assert_eq!(previous[0]["op"], answer["op"]);
    assert_eq!(previous[0]["request"], 1);
    assert_eq!(previous[0]["rev"], 2);
    assert_eq!(previous[0]["question"], "保留哪个字段？");
    assert_eq!(ctx["controllerAnswer"]["rev"], 3);
    assert!(next.prompt.contains("controllerAnswer.previous"));
    assert!(dispatch::next(&store::db()?)?.is_none());
    Ok(())
}

#[test]
fn repeated_start_failures_keep_advice_and_report_until_dispatch() -> Result<()> {
    let criteria: Vec<_> = (1..=16).map(|i| format!("条件 {i}")).collect();
    let mid = setup(json!({"releaseRules":{"criteria":criteria},"maxFixes":3}))?;
    finish_lead(claim("lead")?)?;
    let checks = report(
        claim("review")?,
        "blocked",
        &"甲".repeat(670),
        &"乙".repeat(670),
    )?;
    assert!(checks.to_string().len() > 58000);
    let s = status(&mid)?;
    let q = json!({"cmd":"mission","id":mid,"action":"advise","op":id(),"epoch":s["epoch"],
        "seq":s["help"]["seq"],"text":"按实测结果保留旧格式"});
    let receipt = execute(&q)?;
    let path = PathBuf::from(text(&s["lead"], "path")).join("result.txt");
    for rev in 2..=3 {
        fs::write(&path, "不匹配")?;
        fail_before_dispatch(&mid, rev)?;
        let mut repair = rework(&mid)?;
        repair["text"] = json!(format!("恢复第 {rev} 轮，参考原决定"));
        require_rejection(&mid, &repair)?;
        fs::write(&path, "r1")?;
        assert_eq!(execute(&repair)?["fixes"], rev);
    }
    assert_eq!(execute(&q)?, receipt);
    for n in 0..25 {
        decide(&mid, "post", json!({"text":format!("留言 {n}")}))?;
    }
    let mut next = claim("lead")?;
    assert_eq!(next.rev, 4);
    let ctx = agent::tool(&next, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["reviewFeedback"]["checks"], checks);
    assert_eq!(ctx["reviewFeedback"]["seq"], q["seq"]);
    let prior = ctx["controllerAnswer"]["previous"].as_array().unwrap();
    assert_eq!(prior.len(), 2);
    assert_eq!(prior[0]["text"], q["text"]);
    assert_eq!(prior[0]["seq"], q["seq"]);
    assert_eq!(prior[1]["text"], "恢复第 2 轮，参考原决定");
    assert!(prior[1].get("previous").is_none());
    assert_eq!(ctx["controllerAnswer"]["text"], "恢复第 3 轮，参考原决定");
    assert!(next.prompt.contains("reviewFeedback"));
    assert!(dispatch::next(&store::db()?)?.is_none());
    // The new turn really executes and legitimately changes the saved copy.
    // Its next question must not inherit the previous instructions.
    next.sent = true;
    store::save(&store::db()?, &mut next)?;
    agent::tool(
        &next,
        "forge_message",
        &id(),
        &json!({"needsAnswer":true,"text":"新问题"}),
    )?;
    fs::write(&path, "本轮新成果")?;
    engine::measure(&next, false)?;
    store::edit(&next.id, next.rev, |_, w| {
        w.status = "done".into();
        Ok(())
    })?;
    tick()?;
    decide(&mid, "answer", json!({"text":"新决定"}))?;
    let current = claim("lead")?;
    let ctx = agent::tool(&current, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["controllerAnswer"]["text"], "新决定");
    assert!(ctx["controllerAnswer"].get("previous").is_none());
    assert_eq!(fs::read_to_string(&path)?, "本轮新成果");
    assert_eq!(status(&mid)?["fixes"], 3);
    Ok(())
}

#[test]
fn peer_and_consult_follows_protect_independent_work_without_charging_a_repair() -> Result<()> {
    for peer in [true, false] {
        let mid = setup(json!({"mode":"copy","peer":peer,"allowConsult":!peer}))?;
        let mut lead = claim("lead")?;
        if !peer {
            agent::tool(&lead, "forge_delegate", &id(), &json!({"task":"核对输出"}))?;
        }
        let path = PathBuf::from(&lead.path).join("result.txt");
        fs::write(&path, "独立成果")?;
        lead.status = "done".into();
        lead.digest = text(&workspace::measure(&lead)?, "digest").into();
        store::save(&store::db()?, &mut lead)?;
        tick()?;
        if peer {
            assert_eq!(status(&mid)?["phase"], "waiting_peer");
            decide(&mid, "submit", json!({"name":"sample.md","text":"样例"}))?;
        } else {
            let mut consult = claim("consult")?;
            consult.status = "done".into();
            consult.reply = "已核对".into();
            store::save(&store::db()?, &mut consult)?;
        }
        tick()?;
        fs::remove_file(&path)?;
        fail_before_dispatch(&mid, 2)?;
        let q = rework(&mid)?;
        require_rejection(&mid, &q)?;
        assert_eq!(status(&mid)?["fixes"], 0);
        fs::write(&path, "独立成果")?;
        assert_eq!(execute(&q)?["fixes"], 1);
        assert_eq!(claim("lead")?.rev, 3);
    }
    Ok(())
}
