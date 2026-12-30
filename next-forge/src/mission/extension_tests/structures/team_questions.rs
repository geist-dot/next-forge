//! A timing obligation and a controller question must both survive the
//! scheduler step, in either order. Only the model replies are simulated.
use super::*;

fn context(w: &Work) -> Result<Value> {
    agent::tool(w, "forge_mission_context", &id(), &json!({}))
}

fn ask(a: &Work) -> Result<()> {
    agent::tool(
        a,
        "forge_message",
        &id(),
        &json!({"needsAnswer":true,"text":"保留原输入吗？"}),
    )?;
    Ok(())
}

fn start(max: u64) -> Result<(String, Value, Work)> {
    let mid = setup(json!({"mode":"copy","owner":"external","structure":"team",
        "maxRoles":max,"teamTurns":24,"maxFixes":2}))?;
    let token = decide(&mid, "bind", json!({}))?["token"].clone();
    let a = claim("lead")?;
    context(&a)?;
    fs::write(PathBuf::from(&a.path).join("result.txt"), "待审核")?;
    Ok((mid, token, a))
}

fn cross(mid: &str) -> Result<Value> {
    store::db()?.execute(
        "UPDATE missions SET body=json_set(body,'$.team.carried',600000) WHERE id=?",
        [mid],
    )?;
    tick()?;
    let s = status(mid)?;
    assert_eq!(s["team"]["obligation"]["source"], "timer");
    Ok(s["team"]["obligation"]["id"].clone())
}

fn finish(mut w: Work) -> Result<()> {
    w.digest = text(&workspace::measure(&w)?, "digest").into();
    complete(w)
}

fn audit(b: Work, outcome: &str) -> Result<()> {
    audit_with_need(b, outcome, "wait")
}

fn audit_with_need(b: Work, outcome: &str, need: &str) -> Result<()> {
    let v = context(&b)?;
    if b.rev == 1 {
        assert_eq!(v["entryCheck"]["phase"], "initial");
        agent::tool(
            &b,
            "forge_first_check",
            &id(),
            &json!({"status":"risk",
            "evidence":"两处入口处理不同","check":"核对旧输入与正常输入"}),
        )?;
        assert_eq!(context(&b)?["entryCheck"]["phase"], "compare");
    } else {
        assert_eq!(v["entryCheck"]["phase"], "compare");
        assert_eq!(v["entryCheck"]["initial"]["thread"], b.thread);
        assert_eq!(v["entryCheck"]["initial"]["rev"], 1);
    }
    agent::tool(
        &b,
        "forge_route_audit",
        &id(),
        &json!({"outcome":outcome,
        "evidence":"核对旧输入、正常输入及相邻入口","action":"保留原输入","need":need}),
    )?;
    complete(b)
}

fn queued(mid: &str, token: &Value) -> Result<()> {
    let s = status(mid)?;
    assert_eq!(s["help"]["canQueueAnswer"], true);
    decide(
        mid,
        "queue-answer",
        json!({"token":token,"text":"保留原输入",
        "request":s["help"]["id"],"rev":s["help"]["rev"]}),
    )?;
    Ok(())
}

fn answer(mid: &str, token: &Value) -> Result<()> {
    let s = status(mid)?;
    assert_eq!(s["phase"], "blocked");
    assert_eq!(s["help"]["canAnswer"], true);
    let q = json!({"cmd":"mission","id":mid,"epoch":s["epoch"],"op":id(),
        "action":"answer","token":token,"text":"保留原输入"});
    let acknowledged = execute(&q)?;
    assert_eq!(execute(&q)?, acknowledged);
    assert!(decide(mid, "answer", json!({"text":"重复答复","token":token})).is_err());
    Ok(())
}

#[test]
fn timer_before_or_after_question_keeps_one_audit_and_corrects_on_the_same_threads() -> Result<()> {
    for early in [false, true] {
        let (mid, token, a) = start(6)?;
        if early {
            ask(&a)?;
            queued(&mid, &token)?;
        }
        let obligation = cross(&mid)?;
        let b = claim("builder")?;
        if !early {
            ask(&a)?;
        }
        // Arrange both completion orders. A's question never authorizes a
        // change of version until the current auditor's reply is certified.
        if early {
            finish(a.clone())?;
            assert_eq!(status(&mid)?["earlyAnswer"]["state"], "queued");
            audit(b.clone(), "route")?;
        } else {
            audit(b.clone(), "local")?;
            finish(a.clone())?;
        }
        tick()?;
        if early {
            assert_eq!(status(&mid)?["earlyAnswer"]["state"], "applied");
        } else {
            let path = PathBuf::from(&a.path).join("result.txt");
            fs::write(&path, "未经核对的改稿")?;
            assert!(decide(&mid, "answer", json!({"token":token,"text":"拒收改稿"})).is_err());
            fs::write(path, "待审核")?;
            answer(&mid, &token)?;
        }
        let s = status(&mid)?;
        assert_eq!(s["team"]["obligation"]["id"], obligation);
        assert_eq!(s["team"]["stage"], "correcting");
        assert_eq!(s["team"]["started"], 2);
        assert_eq!(s["fixes"], 1);
        let mut correction = claim("lead")?;
        assert_eq!(correction.thread, a.thread);
        assert_eq!(correction.rev, 2);
        let decision = context(&correction)?["controllerAnswer"].clone();
        assert_eq!(decision["from"], "external");
        assert_eq!(decision["text"], "保留原输入");
        if !early {
            ask(&correction)?;
            finish(correction)?;
            answer(&mid, &token)?;
            correction = claim("lead")?;
            assert_eq!(correction.thread, a.thread);
            assert_eq!(correction.rev, 3);
            assert_eq!(context(&correction)?["controllerAnswer"]["request"], 2);
            assert_eq!(status(&mid)?["fixes"], 1);
        }
        fs::write(
            PathBuf::from(&correction.path).join("result.txt"),
            "已核对原输入",
        )?;
        finish(correction)?;
        let check = claim("builder")?;
        assert_eq!(check.thread, b.thread);
        assert_eq!(check.rev, 2);
        audit(check, "clear")?;
        let s = status(&mid)?;
        assert_eq!(s["team"]["obligation"]["id"], obligation);
        assert_eq!(s["team"]["obligation"]["stage"], "resolved");
        assert_eq!(s["team"]["started"], 2);
        assert_eq!(s["team"]["nextThresholdMs"], 1_200_000);
        tick()?;
        let integration = claim("lead")?;
        assert_eq!(integration.thread, a.thread);
        assert!(context(&integration)?.get("controllerAnswer").is_none());
        finish_lead(integration)?;
        let review = claim("review")?;
        assert_ne!(review.thread, a.thread);
        assert_ne!(review.thread, b.thread);
        report(
            review,
            "pass",
            "已独立复核当前版本",
            "核对正常样本和异常样本",
        )?;
        let ready = status(&mid)?;
        assert_eq!(ready["phase"], "ready");
        decide(
            &mid,
            "approve",
            json!({"token":token,"seq":ready["candidate"]["seq"],
            "checks":ready["checks"],"confirm":true}),
        )?;
        let result = decide(&mid, "pickup", json!({"token":token}))?;
        assert_eq!(result["phase"], "delivered");
        assert_eq!(result["candidate"]["verified"], true);
    }
    Ok(())
}

#[test]
fn clear_does_not_drop_a_queued_or_immediate_controller_answer() -> Result<()> {
    for (early, need) in [(false, "wait"), (true, "wait"), (true, "build")] {
        let (mid, token, a) = start(6)?;
        ask(&a)?;
        if early {
            queued(&mid, &token)?;
        }
        let obligation = cross(&mid)?;
        let b = claim("builder")?;
        finish(a)?;
        audit_with_need(b.clone(), "clear", need)?;
        if need == "build" {
            assert_eq!(status(&mid)?["earlyAnswer"]["state"], "queued");
            let trial = claim("builder")?;
            assert_eq!(trial.thread, b.thread);
            assert_eq!(context(&trial)?["assignment"]["role"], "builder");
            agent::tool(
                &trial,
                "forge_contribution",
                &id(),
                &json!({"file":"result.txt","content":"保留原输入","verification":"核对入口"}),
            )?;
            complete(trial)?;
        }
        tick()?;
        if early {
            assert_eq!(status(&mid)?["earlyAnswer"]["state"], "applied");
        } else {
            answer(&mid, &token)?;
        }
        let next = claim("lead")?;
        assert_eq!(context(&next)?["controllerAnswer"]["text"], "保留原输入");
        let s = status(&mid)?;
        assert_eq!(s["fixes"], 0);
        assert_eq!(s["team"]["obligation"]["id"], obligation);
        assert_eq!(s["team"]["obligation"]["stage"], "resolved");
    }
    Ok(())
}

#[test]
fn answering_a_lead_question_never_settles_a_power_conflict() -> Result<()> {
    let (mid, token, a) = start(6)?;
    let obligation = cross(&mid)?;
    let b = claim("builder")?;
    ask(&a)?;
    queued(&mid, &token)?;
    audit(b.clone(), "power")?;
    finish(a)?;
    tick()?;
    let s = status(&mid)?;
    assert_eq!(s["earlyAnswer"]["state"], "applied");
    assert_eq!(s["team"]["stage"], "correction");
    assert_eq!(s["team"]["authorityRequired"], true);
    assert_eq!(s["team"]["obligation"]["id"], obligation);
    assert_eq!(s["fixes"], 0);
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    let mut q = json!({"token":token,"decision":"resolve","teamVersion":s["team"]["version"],
        "reason":"核对授权","revise":"已核查争议指令，请复查原范围"});
    assert!(decide(&mid, "team-change", q.clone()).is_err());
    q["authority"] = json!(true);
    decide(&mid, "team-change", q)?;
    let check = claim("builder")?;
    assert_eq!(check.thread, b.thread);
    audit(check, "clear")?;
    let s = status(&mid)?;
    assert_eq!(s["team"]["stage"], "decision");
    decide(
        &mid,
        "team-change",
        json!({"token":token,"authority":true,"decision":"hold",
        "reason":"维持原岗","teamVersion":s["team"]["version"]}),
    )?;
    tick()?;
    let a = claim("lead")?;
    assert_eq!(context(&a)?["controllerAnswer"]["text"], "保留原输入");
    Ok(())
}

#[test]
fn question_limit_requires_explicit_rework_and_preserves_the_original_auditor() -> Result<()> {
    let (mid, token, a) = start(6)?;
    store::db()?.execute(
        "UPDATE missions SET body=json_set(body,'$.questions',3) WHERE id=?",
        [&mid],
    )?;
    ask(&a)?;
    let obligation = cross(&mid)?;
    let b = claim("builder")?;
    audit(b.clone(), "local")?;
    finish(a)?;
    tick()?;
    let s = status(&mid)?;
    assert_eq!(s["phase"], "blocked");
    assert!(s["questionStop"].is_object());
    assert!(s["reworkBlocker"].is_null());
    assert!(decide(&mid, "answer", json!({"token":token,"text":"不是新的答复"})).is_err());
    decide(
        &mid,
        "rework",
        json!({"token":token,"text":"仅修正审计问题"}),
    )?;
    let correction = claim("lead")?;
    assert_eq!(
        context(&correction)?["controllerAnswer"]["action"],
        "rework"
    );
    assert_eq!(status(&mid)?["fixes"], 1);
    finish(correction)?;
    let check = claim("builder")?;
    assert_eq!(check.thread, b.thread);
    assert_eq!(status(&mid)?["team"]["obligation"]["id"], obligation);
    Ok(())
}

#[test]
fn answering_at_the_role_cap_does_not_authorize_an_independent_clearance() -> Result<()> {
    let (mid, token, a) = start(1)?;
    ask(&a)?;
    let obligation = cross(&mid)?;
    finish(a)?;
    answer(&mid, &token)?;
    let t = status(&mid)?["team"].clone();
    assert_eq!(t["stage"], "escalated");
    assert_eq!(t["obligation"]["id"], obligation);
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    let mut resolve = json!({"token":token,"decision":"resolve","reason":"独立检查",
        "teamVersion":t["version"],"revise":"控制者核查原件和相邻入口"});
    assert!(decide(&mid, "team-change", resolve.clone()).is_err());
    resolve["authority"] = json!(true);
    decide(&mid, "team-change", resolve)?;
    tick()?;
    let a = claim("lead")?;
    assert_eq!(context(&a)?["controllerAnswer"]["text"], "保留原输入");
    Ok(())
}
