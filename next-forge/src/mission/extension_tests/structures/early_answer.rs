//! Exercise the interval between the builder's question and the normal
//! blocked transition. Only the model replies are simulated.
use super::*;

fn ask(lead: &Work) -> Result<()> {
    agent::tool(
        lead,
        "forge_message",
        &id(),
        &json!({"needsAnswer":true,"text":"保留旧输入吗？"}),
    )?;
    Ok(())
}

fn finish_asking(mut lead: Work) -> Result<()> {
    fs::write(PathBuf::from(&lead.path).join("result.txt"), "独立部分")?;
    lead.digest = text(&workspace::measure(&lead)?, "digest").into();
    lead.reply = "独立部分已完成，等待决定".into();
    complete(lead)
}

fn during_inspection() -> Result<String> {
    let mid = setup(json!({"structure":"small","mode":"copy"}))?;
    check(false)?;
    let lead = claim("lead")?;
    ask(&lead)?;
    finish_asking(lead)?;
    let s = status(&mid)?;
    assert_eq!(s["lead"]["status"], "done");
    assert_eq!(s["phase"], "working");
    assert_eq!(s["supervision"]["stage"], "checking");
    assert_eq!(s["help"]["request"], "保留旧输入吗？");
    assert_eq!(s["help"]["canAnswer"], false);
    Ok(mid)
}

#[test]
fn manual_answer_waits_for_last_inspection_and_current_epoch() -> Result<()> {
    let mid = during_inspection()?;
    let early = status(&mid)?;
    let mut answer = json!({"cmd":"mission","id":mid,"op":id(),"action":"answer",
        "epoch":early["epoch"],"text":"保留旧输入"});
    assert!(execute(&answer).is_err());
    assert_eq!(status(&mid)?, early);
    check(false)?;
    tick()?;
    let ready = status(&mid)?;
    assert_eq!(ready["phase"], "blocked");
    assert_eq!(ready["help"]["canAnswer"], true);
    assert_ne!(ready["epoch"], early["epoch"]);
    assert!(execute(&answer).is_err());
    answer["epoch"] = ready["epoch"].clone();
    let accepted = execute(&answer)?;
    assert_eq!(accepted["rev"], 2);
    assert_eq!(accepted["fixes"], 0);
    assert_eq!(execute(&answer)?, accepted);
    Ok(())
}

fn queue(s: &Value) -> Value {
    json!({"cmd":"mission","id":s["id"],"op":id(),"action":"queue-answer",
        "epoch":s["epoch"],"request":s["help"]["id"],"rev":s["help"]["rev"],
        "text":"保留字段 INPUT_V1"})
}

fn count(s: &Value, event: &str) -> usize {
    s["history"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["event"] == event)
        .count()
}

fn assert_expired(s: &Value) {
    assert_eq!(s["earlyAnswer"]["state"], "expired");
    assert!(!text(&s["earlyAnswer"], "reason").is_empty());
    assert_eq!(count(s, "answer.expired"), 1);
    assert_eq!(count(s, "answer"), 0);
    assert_eq!(s["lead"]["rev"], 1);
    assert_eq!(s["fixes"], 0);
    assert!(!s.to_string().contains("INPUT_V1"));
}

#[test]
fn first_read_after_finish_keeps_queued_answer_private_through_inspection_and_follow() -> Result<()>
{
    let mid = setup(json!({"structure":"small","mode":"copy"}))?;
    let first = claim("inspector")?;
    let lead = claim("lead")?;
    ask(&lead)?;
    let q = queue(&status(&mid)?);
    let registered = execute(&q)?;
    finish_asking(lead)?;
    let ctx = agent::tool(&first, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(
        ctx["supervision"]["observations"]["publicMessage"],
        "独立部分已完成，等待决定"
    );
    assert!(!ctx.to_string().contains("INPUT_V1"));
    receipt(&first, false)?;
    let pending = status(&mid)?;
    assert_eq!(pending["lead"]["rev"], 1);
    assert_eq!(pending["earlyAnswer"]["state"], "queued");
    assert!(!pending.to_string().contains("INPUT_V1"));
    complete(first)?;
    tick()?;
    let inspecting = claim("inspector")?;
    let resumed = claim("lead")?;
    assert_eq!(resumed.rev, 2);
    agent::tool(
        &resumed,
        "forge_message",
        &id(),
        &json!({"text":"按决定复测","needsAnswer":false}),
    )?;
    let ctx = agent::tool(&inspecting, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["supervision"]["observations"]["progress"], "按决定复测");
    assert_eq!(ctx["supervision"]["observations"]["publicMessage"], "");
    assert!(!ctx.to_string().contains("INPUT_V1"));
    receipt(&inspecting, false)?;
    complete(inspecting)?;
    let s = status(&mid)?;
    assert_eq!(count(&s, "supervision.merged"), 2);
    assert_eq!(count(&s, "supervision.superseded"), 0);
    assert_eq!(count(&s, "answer"), 1);
    assert_eq!(s["earlyAnswer"]["state"], "applied");
    assert_eq!(execute(&q)?, registered);
    finish_lead(resumed)?;
    report(claim("review")?, "pass", "按决定核验", "result.txt")?;
    assert_eq!(status(&mid)?["phase"], "delivered");
    Ok(())
}

#[test]
fn queue_during_final_inspection_commits_only_after_clear_and_only_once() -> Result<()> {
    let mid = during_inspection()?;
    let s = status(&mid)?;
    assert_eq!(s["help"]["canQueueAnswer"], true);
    let q = queue(&s);
    let receipt = execute(&q)?;
    assert_eq!(receipt["earlyAnswer"]["state"], "queued");
    assert_eq!(receipt["epoch"], s["epoch"]);
    let inspector = claim("inspector")?;
    super::receipt(&inspector, false)?;
    tick()?;
    let waiting = status(&mid)?;
    assert_eq!(waiting["help"]["canAnswer"], false);
    assert_eq!(waiting["help"]["canQueueAnswer"], false);
    assert_eq!(waiting["earlyAnswer"], receipt["earlyAnswer"]);
    assert_eq!(waiting["lead"], s["lead"]);
    assert_eq!(count(&waiting, "answer"), 0);
    assert!(!waiting.to_string().contains("INPUT_V1"));
    assert!(dispatch::next(&store::db()?)?.is_none());
    assert_eq!(execute(&q)?, receipt);
    for key in ["op", "text"] {
        let mut collision = q.clone();
        collision[key] = json!(id());
        assert!(execute(&collision).is_err());
    }
    complete(inspector)?;
    assert_eq!(status(&mid)?["lead"]["rev"], 1);
    tick()?;
    let next = status(&mid)?;
    assert_eq!(next["earlyAnswer"]["state"], "applied");
    assert_eq!(next["earlyAnswer"]["op"], q["op"]);
    assert_eq!(next["earlyAnswer"]["nextRev"], 2);
    assert_eq!(next["lead"]["status"], "queued");
    assert_eq!(next["lead"]["rev"], 2);
    assert_eq!(next["fixes"], 0);
    assert_eq!(next["questions"], 1);
    assert!(next["help"].is_null());
    assert_eq!(count(&next, "answer.queued"), 1);
    assert_eq!(count(&next, "answer"), 1);
    let events = next["history"].as_array().unwrap();
    let answer = events.iter().position(|e| e["event"] == "answer").unwrap();
    assert_eq!(events[answer - 1]["event"], "blocked");
    assert_eq!(events[answer - 1]["data"]["detail"]["needsAnswer"], true);
    assert_eq!(events[answer]["data"]["op"], q["op"]);
    assert_eq!(events[answer]["data"]["from"], "operator");
    assert_eq!(execute(&q)?, receipt);
    tick()?;
    assert_eq!(status(&mid)?, next);
    check(false)?;
    let lead = claim("lead")?;
    let ctx = agent::tool(&lead, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["controllerAnswer"]["text"], q["text"]);
    assert_eq!(ctx["controllerAnswer"]["question"], s["help"]["request"]);
    assert_eq!(ctx["controllerAnswer"]["rev"], 2);
    assert!(dispatch::next(&store::db()?)?.is_none());
    finish_lead(lead)?;
    report(claim("review")?, "pass", "按原约定交付", "result.txt")?;
    assert_eq!(status(&mid)?["phase"], "delivered");
    Ok(())
}

#[test]
fn full_external_answer_stays_private_through_superseded_inspection_and_requires_approval()
-> Result<()> {
    let mid = setup(json!({"structure":"full","owner":"external","mode":"copy"}))?;
    let token = decide(&mid, "bind", json!({}))?["token"].clone();
    plan("planning", "初验")?;
    check(true)?;
    plan("dispatching", "补充核验")?;
    let lead = claim("lead")?;
    ask(&lead)?;
    let mut q = queue(&status(&mid)?);
    q["token"] = token.clone();
    let registered = execute(&q)?;
    assert_eq!(registered["earlyAnswer"]["from"], "external");
    let ctx = agent::tool(&lead, "forge_mission_context", &id(), &json!({}))?;
    assert!(!ctx.to_string().contains("INPUT_V1"));
    assert!(ctx.get("controllerAnswer").is_none());
    agent::tool(
        &lead,
        "forge_message",
        &id(),
        &json!({"needsAnswer":false,"text":"开始独立检查"}),
    )?;
    tick()?;
    let old = claim("inspector")?;
    receipt(&old, false)?;
    finish_asking(lead)?;
    complete(old)?;
    let pending = status(&mid)?;
    assert_eq!(count(&pending, "supervision.superseded"), 1);
    assert_eq!(pending["earlyAnswer"]["state"], "queued");
    assert_eq!(pending["lead"]["rev"], 1);
    assert_eq!(pending["supervision"]["stage"], "checking");
    assert!(!pending.to_string().contains(token.as_str().unwrap()));
    check(false)?;
    tick()?;
    assert_eq!(execute(&q)?, registered);
    check(false)?;
    let next = claim("lead")?;
    let ctx = agent::tool(&next, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["controllerAnswer"]["from"], "external");
    assert_eq!(ctx["controllerAnswer"]["text"], q["text"]);
    finish_lead(next)?;
    report(claim("review")?, "pass", "已核对旧输入", "result.txt")?;
    let ready = decide(&mid, "pickup", json!({"token":token}))?;
    assert_eq!(ready["phase"], "ready");
    assert_eq!(ready["fixes"], 0);
    assert_eq!(ready["rolesCovered"], true);
    decide(
        &mid,
        "approve",
        json!({"token":token,"confirm":true,
        "seq":ready["candidate"]["seq"],"checks":ready["checks"]}),
    )?;
    assert_eq!(status(&mid)?["phase"], "delivered");
    Ok(())
}

#[test]
fn legacy_question_pins_rev_request_and_epoch_without_replaying_on_a_new_question() -> Result<()> {
    let mid = setup(json!({"maxFixes":0}))?;
    let lead = claim("lead")?;
    ask(&lead)?;
    let s = status(&mid)?;
    let q = queue(&s);
    for (key, bad) in [
        ("request", json!(2)),
        ("rev", json!(2)),
        ("epoch", json!(2)),
        ("seq", json!(1)),
        ("text", json!("  ")),
        ("text", json!("甲".repeat(3000))),
    ] {
        let mut other = q.clone();
        other[key] = bad;
        assert!(execute(&other).is_err());
    }
    assert_eq!(status(&mid)?, s);
    let first = execute(&q)?;
    finish_asking(lead)?;
    assert_eq!(status(&mid)?["earlyAnswer"]["state"], "applied");
    let next = claim("lead")?;
    ask(&next)?;
    assert_eq!(execute(&q)?, first);
    let second = status(&mid)?;
    assert_eq!(second["help"]["id"], 2);
    assert_eq!(second["help"]["canQueueAnswer"], true);
    let mut stale = q.clone();
    stale["epoch"] = second["epoch"].clone();
    stale["op"] = json!(id());
    assert!(execute(&stale).is_err());
    finish_asking(next)?;
    assert_eq!(status(&mid)?["phase"], "blocked");
    assert!(execute(&queue(&status(&mid)?)).is_err());
    decide(&mid, "answer", json!({"text":"改用新字段"}))?;
    let ctx = agent::tool(&claim("lead")?, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["controllerAnswer"]["text"], "改用新字段");
    assert_eq!(ctx["controllerAnswer"]["request"], 2);
    assert_eq!(ctx["fixes"], 0);
    Ok(())
}

#[test]
fn pause_rebind_handoff_revoke_submission_and_cancel_invalidate_once() -> Result<()> {
    for action in ["pause", "bind", "handoff", "revoke", "submit", "cancel"] {
        let owner = if action == "handoff" {
            "codex"
        } else {
            "external"
        };
        let mid = setup(json!({"owner":owner,"peer":true}))?;
        let token = decide(&mid, "bind", json!({}))?["token"].clone();
        let lead = claim("lead")?;
        ask(&lead)?;
        let mut q = queue(&status(&mid)?);
        q["token"] = token.clone();
        if owner == "codex" {
            assert_eq!(
                decide(&mid, "status", json!({"token":token}))?["help"]["canQueueAnswer"],
                false
            );
            assert!(execute(&q).is_err());
            q.as_object_mut().unwrap().remove("token");
        }
        let original = execute(&q)?;
        match action {
            "handoff" => {
                decide(&mid, "pause", json!({}))?;
                decide(&mid, "handoff", json!({"confirm":true}))?;
            }
            "submit" => {
                decide(&mid, "submit", json!({"name":"case.md","text":"新附件"}))?;
            }
            _ => {
                decide(&mid, action, json!({}))?;
            }
        }
        assert_expired(&status(&mid)?);
        if matches!(action, "bind" | "revoke") {
            assert!(execute(&q).is_err());
        } else {
            assert_eq!(execute(&q)?, original);
        }
        if action == "cancel" {
            assert_eq!(status(&mid)?["phase"], "cancelled");
            continue;
        }
        if status(&mid)?["phase"] == "paused" {
            decide(&mid, "resume", json!({}))?;
        }
        finish_asking(lead)?;
        let end = status(&mid)?;
        assert_expired(&end);
        assert_eq!(end["phase"], "blocked");
        assert_eq!(end["help"]["canAnswer"], true);
    }
    Ok(())
}

#[test]
fn risk_or_missing_inspection_never_uses_the_queued_answer() -> Result<()> {
    for risk in [true, false] {
        let mid = during_inspection()?;
        execute(&queue(&status(&mid)?))?;
        let inspector = claim("inspector")?;
        if risk {
            receipt(&inspector, true)?;
        }
        complete(inspector)?;
        tick()?;
        let s = status(&mid)?;
        assert_expired(&s);
        assert_eq!(s["phase"], "blocked");
        assert!(dispatch::next(&store::db()?)?.is_none());
        if !risk {
            assert_eq!(s["supervision"]["canRetry"], true);
            assert_eq!(s["help"]["canAnswer"], false);
            assert!(decide(&mid, "answer", json!({"text":"不得跳过监察"})).is_err());
            decide(&mid, "retry-supervision", json!({"confirm":true}))?;
            check(false)?;
            tick()?;
        }
        let current = status(&mid)?;
        assert_expired(&current);
        assert_eq!(current["help"]["canAnswer"], true);
        assert!(
            current["help"]["source"].is_null(),
            "still the original question"
        );
        decide(&mid, "answer", json!({"text":"已核对监察意见，继续"}))?;
    }
    Ok(())
}

#[test]
fn inspection_only_decisions_do_not_borrow_a_builder_question() -> Result<()> {
    for prior in [0, 1] {
        let mid = if prior == 1 {
            let mid = during_inspection()?;
            execute(&queue(&status(&mid)?))?;
            check(false)?;
            tick()?;
            assert_eq!(status(&mid)?["earlyAnswer"]["state"], "applied");
            mid
        } else {
            setup(json!({"structure":"small","mode":"copy"}))?
        };
        check(false)?;
        finish_asking(claim("lead")?)?;
        check(true)?;
        tick()?;
        let stopped = status(&mid)?;
        assert_eq!(stopped["phase"], "blocked");
        assert_eq!(stopped["help"]["source"], "supervision");
        assert_eq!(stopped["help"]["rev"], prior + 1);
        assert_eq!(stopped["questions"], prior);
        assert_eq!(stopped["help"]["canQueueAnswer"], false);
        assert_eq!(stopped["help"]["canAnswer"], true);
        assert!(execute(&queue(&stopped)).is_err());
        decide(&mid, "pause", json!({}))?;
        assert_eq!(status(&mid)?["help"]["source"], "supervision");
        decide(&mid, "resume", json!({}))?;
        let c = store::db()?;
        let m = load(&c, &mid)?;
        for _ in 0..101 {
            log(&c, &m, "message", json!({"text":"不替代监察决定"}))?;
        }
        let s = status(&mid)?;
        assert_eq!(count(&s, "blocked"), 0);
        assert_eq!(s["help"]["source"], "supervision");
        let receipt = decide(&mid, "answer", json!({"text":"核对两个入口后继续"}))?;
        assert_eq!(receipt["source"], "supervision");
        let resumed = status(&mid)?;
        let answer = resumed["history"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["event"] == "answer")
            .unwrap();
        assert_eq!(answer["data"]["source"], "supervision");
        assert!(resumed["help"].is_null());
        assert_eq!(resumed["lead"]["rev"], prior + 2);
        assert_eq!(resumed["questions"], prior);
        assert_eq!(resumed["fixes"], 0);
    }
    Ok(())
}

#[test]
fn changed_copy_expires_instead_of_following_or_retrying_after_restoration() -> Result<()> {
    let mid = during_inspection()?;
    let original = status(&mid)?;
    let q = queue(&original);
    let recorded = execute(&q)?;
    let path = PathBuf::from(text(&original["lead"], "path")).join("result.txt");
    let saved = fs::read(&path)?;
    fs::write(&path, "等待期间改动")?;
    check(false)?;
    tick()?;
    let stopped = status(&mid)?;
    assert_expired(&stopped);
    assert_eq!(stopped["phase"], "blocked");
    assert_eq!(stopped["help"]["request"], original["help"]["request"]);
    assert!(text(&stopped["earlyAnswer"], "reason").contains("计量"));
    assert!(decide(&mid, "answer", json!({"text":"不能混入改动"})).is_err());
    fs::write(&path, saved)?;
    tick()?;
    assert_eq!(execute(&q)?, recorded);
    assert_eq!(status(&mid)?, stopped);
    assert_eq!(
        decide(&mid, "answer", json!({"text":"已恢复原件"}))?["rev"],
        2
    );
    Ok(())
}

#[test]
fn unknown_lead_or_consult_requires_a_new_decision_even_after_reconciliation() -> Result<()> {
    for consult in [false, true] {
        let mid = setup(json!({"allowConsult":consult}))?;
        let lead = claim("lead")?;
        if consult {
            agent::tool(
                &lead,
                "forge_delegate",
                &id(),
                &json!({"task":"查明输入来源"}),
            )?;
        }
        ask(&lead)?;
        let q = queue(&status(&mid)?);
        let registration = execute(&q)?;
        let mut interrupted = if consult {
            finish_asking(lead)?;
            claim("consult")?
        } else {
            lead
        };
        interrupted.sent = true;
        store::save(&store::db()?, &mut interrupted)?;
        engine::measure(&interrupted, true)?;
        engine::break_run(&interrupted, "发出后中断")?;
        tick()?;
        let stopped = status(&mid)?;
        assert_expired(&stopped);
        assert_eq!(stopped["help"]["request"], "保留旧输入吗？");
        assert_eq!(stopped["help"]["blocker"]["id"], interrupted.id);
        assert_eq!(stopped["help"]["canAnswer"], false);
        store::apply(
            &json!({"cmd":"resolve","id":interrupted.id,"rev":interrupted.rev,
            "op":id(),"confirmed":true,"reason":"已核对工作停止"}),
        )?;
        tick()?;
        let ready = status(&mid)?;
        assert_expired(&ready);
        assert_eq!(ready["help"]["canAnswer"], true);
        assert_eq!(execute(&q)?, registration);
        assert!(dispatch::next(&store::db()?)?.is_none());
        decide(&mid, "answer", json!({"text":"本次核对后重新答复"}))?;
        let lead = claim("lead")?;
        assert!(!lead.prompt.contains("INPUT_V1"));
    }
    Ok(())
}

#[test]
fn competing_operators_cannot_replace_a_registration_or_create_two_follows() -> Result<()> {
    let mid = setup(json!({"owner":"external"}))?;
    let token = decide(&mid, "bind", json!({}))?["token"].clone();
    let lead = claim("lead")?;
    ask(&lead)?;
    let s = status(&mid)?;
    let local = queue(&s);
    let mut remote = queue(&s);
    remote["token"] = token;
    remote["text"] = json!("使用另一种输入");
    let path = root();
    let gate = std::sync::Barrier::new(2);
    let submit = |q: &Value| {
        TEST_ROOT.set(Some(path.clone()));
        gate.wait();
        execute(q)
    };
    let (a, b) = std::thread::scope(|scope| {
        let a = scope.spawn(|| submit(&local));
        let b = scope.spawn(|| submit(&remote));
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_ne!(a.is_ok(), b.is_ok());
    let winner = if a.is_ok() { &local } else { &remote };
    let receipt = a.or(b)?;
    finish_asking(lead)?;
    assert_eq!(execute(winner)?, receipt);
    assert_eq!(count(&status(&mid)?, "answer"), 1);
    let next = claim("lead")?;
    let ctx = agent::tool(&next, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["controllerAnswer"]["op"], winner["op"]);
    assert_eq!(ctx["controllerAnswer"]["text"], winner["text"]);
    assert!(dispatch::next(&store::db()?)?.is_none());
    Ok(())
}

#[test]
fn altered_attachment_rolls_back_the_decision_and_keeps_the_original_question() -> Result<()> {
    let mid = setup(json!({"mode":"copy","peer":true}))?;
    decide(&mid, "submit", json!({"name":"case.md","text":"原附件"}))?;
    let lead = claim("lead")?;
    agent::tool(&lead, "forge_mission_context", &id(), &json!({}))?;
    ask(&lead)?;
    let s = status(&mid)?;
    let q = queue(&s);
    execute(&q)?;
    let path = PathBuf::from(text(&s["submission"], "path"));
    let saved = fs::read(&path)?;
    fs::write(&path, "等待时被改写")?;
    finish_asking(lead)?;
    let stopped = status(&mid)?;
    assert_expired(&stopped);
    assert_eq!(stopped["help"]["request"], s["help"]["request"]);
    assert!(dispatch::next(&store::db()?)?.is_none());
    fs::write(&path, saved)?;
    tick()?;
    assert_eq!(status(&mid)?, stopped);
    decide(&mid, "answer", json!({"text":"已核对原附件"}))?;
    let ctx = agent::tool(&claim("lead")?, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["controllerAnswer"]["question"], s["help"]["request"]);
    assert_eq!(
        ctx["controllerAnswer"]["submissionVersion"],
        s["submission"]["version"]
    );
    Ok(())
}

#[test]
fn neither_regular_mail_nor_a_review_request_can_queue_a_builder_decision() -> Result<()> {
    let mid = setup(json!({}))?;
    let lead = claim("lead")?;
    agent::tool(
        &lead,
        "forge_message",
        &id(),
        &json!({"text":"仅进度","needsAnswer":false}),
    )?;
    let mut q = queue(&status(&mid)?);
    q["rev"] = json!(1);
    q["request"] = json!(1);
    assert!(execute(&q).is_err());
    finish_lead(lead)?;
    report(claim("review")?, "blocked", "需明确方向", "缺少依据")?;
    let review = status(&mid)?;
    assert_eq!(review["help"]["kind"], "review");
    assert_eq!(review["help"]["canQueueAnswer"], false);
    assert!(execute(&queue(&review)).is_err());
    assert_eq!(status(&mid)?, review);
    Ok(())
}
