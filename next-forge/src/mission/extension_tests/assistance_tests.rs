//! Drive the same Work, sealing, mission tools and SQLite transitions as
//! extension_tests. execute() avoids waking a host. No worker sleeps for help.
use super::*;

fn advise(s: &Value) -> Value {
    json!({"cmd":"mission","action":"advise","id":s["id"],"op":id(),
        "epoch":s["epoch"],"seq":s["help"]["seq"],"text":"核对旧版输入的边界值"})
}

fn end_independent_turn(mut lead: Work) -> Result<()> {
    fs::write(
        PathBuf::from(&lead.path).join("result.txt"),
        "已保存独立部分",
    )?;
    lead.reply = "已保存独立部分".into();
    lead.digest = text(&workspace::measure(&lead)?, "digest").into();
    lead.status = "done".into();
    store::save(&store::db()?, &mut lead)?;
    tick()
}

#[test]
fn unknown_consult_withholds_answer_until_the_specific_work_is_checked() -> Result<()> {
    let mid = setup(json!({"owner":"external","allowConsult":true}))?;
    let token = decide(&mid, "bind", json!({}))?["token"].clone();
    let lead = claim("lead")?;
    let delegation = agent::tool(&lead, "forge_delegate", &id(), &json!({"task":"核对旧版"}))?;
    agent::tool(
        &lead,
        "forge_message",
        &id(),
        &json!({"needsAnswer":true,"text":"采用哪份输入？"}),
    )?;
    end_independent_turn(lead.clone())?;
    assert_eq!(status(&mid)?["phase"], "working");
    let mut consult = claim("consult")?;
    assert_eq!(delegation["work"], consult.id);
    consult.sent = true;
    store::save(&store::db()?, &mut consult)?;
    engine::break_run(&consult, "协查发出后中断")?;
    tick()?;
    let pending = decide(&mid, "status", json!({"token":token}))?;
    assert_eq!(pending["phase"], "blocked");
    let help = &pending["help"];
    assert_eq!(help["request"], "采用哪份输入？");
    assert_eq!(help["canAnswer"], false);
    assert_eq!(help["blocker"]["status"], "unknown");
    assert_eq!(help["blocker"]["duty"], "consult");
    assert_eq!(help["blocker"]["id"], consult.id);
    assert_eq!(help["blocker"]["rev"], consult.rev);
    assert!(text(&help["blocker"], "reason").contains(&consult.id));
    let q = json!({"cmd":"mission","action":"answer","id":mid,"epoch":pending["epoch"],
        "op":id(),"token":token,"text":"采用旧版输入"});
    assert!(execute(&q).is_err());
    assert!(decide(&mid, "answer", json!({"text":"本机也不能跳过核查"})).is_err());
    assert_eq!(status(&mid)?, pending);
    assert!(dispatch::next(&store::db()?)?.is_none());
    store::tx(|c| {
        store::apply_inside(
            c,
            &json!({"cmd":"resolve","id":consult.id,
        "rev":consult.rev,"op":id(),"confirmed":true,"reason":"核查后确认协查已停止"}),
            None,
            None,
        )
    })?;
    let ready = decide(&mid, "status", json!({"token":token}))?;
    assert_eq!(ready["epoch"], pending["epoch"]);
    assert_eq!(ready["consult"]["status"], "stopped");
    assert_eq!(ready["help"]["id"], help["id"]);
    assert_eq!(ready["help"]["canAnswer"], true);
    assert!(ready["help"]["blocker"].is_null());
    let receipt = execute(&q)?;
    assert_eq!(execute(&q)?, receipt);
    assert_eq!(status(&mid)?["fixes"], 0);
    let next = claim("lead")?;
    assert_eq!((next.id.as_str(), next.rev), (lead.id.as_str(), 2));
    let ctx = agent::tool(&next, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["controllerAnswer"]["text"], q["text"]);
    assert!(dispatch::next(&store::db()?)?.is_none());
    // A recorded stop is not a successful consultation. The existing
    // explicit rework rule still applies when no result was collected.
    end_independent_turn(next)?;
    assert_eq!(status(&mid)?["phase"], "blocked");
    assert!(text(&status(&mid)?, "reason").contains("协查未正常交回"));
    Ok(())
}

#[test]
fn advice_keeps_the_original_attachment_and_complete_report_until_turn_ends() -> Result<()> {
    let criteria: Vec<_> = (1..=16).map(|n| format!("条件 {n}")).collect();
    let mid = setup(json!({"peer":true,"owner":"external","maxFixes":3,
        "releaseRules":{"criteria":criteria}}))?;
    let token = decide(&mid, "bind", json!({}))?["token"].clone();
    let submit = |body: &str| {
        decide(
            &mid,
            "submit",
            json!({"token":token,"name":"input.md","text":body}),
        )
    };
    submit("附件 A")?;
    let lead = claim("lead")?;
    agent::tool(&lead, "forge_mission_context", &id(), &json!({}))?;
    finish_lead(lead)?;
    let checks = report(
        claim("review")?,
        "blocked",
        &"甲".repeat(670),
        &"乙".repeat(670),
    )?;
    assert!(checks.to_string().len() > 58000);
    let state = status(&mid)?;
    let mut q = advise(&state);
    q["token"] = token.clone();
    q["text"] = json!("只适用于附件 A 的决定");
    assert_eq!(execute(&q)?["fixes"], 1);
    let assert_pinned = |stage: &str| -> Result<()> {
        decide(&mid, "pause", json!({}))?;
        let paused = status(&mid)?;
        assert_eq!(paused["lead"]["status"], stage);
        assert_eq!(paused["submission"], state["submission"]);
        assert!(submit("附件 B").is_err());
        assert!(decide(&mid, "submit", json!({"name":"input.md","text":"本机换版"})).is_err());
        assert_eq!(status(&mid)?, paused);
        decide(&mid, "resume", json!({}))?;
        Ok(())
    };
    assert_pinned("queued")?;
    let c = store::db()?;
    let m = load(&c, &mid)?;
    for _ in 0..25 {
        log(&c, &m, "message", json!({"text":"普通留言"}))?;
    }
    let lead = claim("lead")?;
    assert_eq!(lead.rev, 2);
    assert!(lead.prompt.contains(text(&q, "text")));
    assert_pinned("running")?;
    let ctx = agent::tool(&lead, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["submission"]["text"], "附件 A");
    assert_eq!(ctx["controllerAnswer"]["text"], q["text"]);
    assert_eq!(ctx["reviewFeedback"]["checks"], checks);
    assert_eq!(ctx["fixes"], 1);
    finish_lead(lead)?;
    report(claim("review")?, "pass", "通过", "复测 A")?;
    assert_eq!(status(&mid)?["phase"], "ready");
    decide(&mid, "pause", json!({}))?;
    submit("附件 B")?;
    decide(&mid, "resume", json!({}))?;
    tick()?;
    let changed = claim("lead")?;
    assert_eq!(changed.rev, 3);
    let ctx = agent::tool(&changed, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["fixes"], 2);
    assert_eq!(ctx["submission"]["text"], "附件 B");
    assert!(ctx.get("controllerAnswer").is_none() && ctx.get("reviewFeedback").is_none());
    assert!(!changed.prompt.contains(text(&q, "text")));
    Ok(())
}

#[test]
fn fourth_lead_question_persists_a_stop_before_sealing_until_explicit_rework() -> Result<()> {
    let mid = setup(json!({"peer":true,"allowConsult":true}))?;
    decide(&mid, "submit", json!({"name":"case.md","text":"原材料"}))?;
    for n in 1..=3 {
        let lead = claim("lead")?;
        agent::tool(&lead, "forge_mission_context", &id(), &json!({}))?;
        agent::tool(
            &lead,
            "forge_message",
            &id(),
            &json!({"needsAnswer":true,"text":format!("决定 {n}")}),
        )?;
        end_independent_turn(lead)?;
        assert_eq!(status(&mid)?["help"]["id"], n);
        decide(&mid, "answer", json!({"text":"采用旧版"}))?;
    }
    let lead = claim("lead")?;
    let question = json!({"needsAnswer":true,"text":"仍需决定第四项冲突"});
    let call = id();
    let response = agent::tool(&lead, "forge_message", &call, &question)?;
    assert_eq!(response["recorded"], false);
    assert_eq!(response["stopAfterTurn"], true);
    assert_eq!(
        response,
        agent::tool(&lead, "forge_message", &call, &question)?
    );
    agent::tool(
        &lead,
        "forge_message",
        &id(),
        &json!({"needsAnswer":true,"text":"不能覆盖首次超限记录"}),
    )?;
    assert!(agent::tool(&lead, "forge_delegate", &id(), &json!({"task":"再派协查"})).is_err());
    agent::tool(
        &lead,
        "forge_message",
        &id(),
        &json!({"needsAnswer":false,"text":"已完成独立部分"}),
    )?;
    let ctx = agent::tool(&lead, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["questionsRemaining"], 0);
    assert_eq!(ctx["questionStop"]["text"], question["text"]);
    assert!(ctx["pendingQuestion"].is_null());
    assert_eq!(status(&mid)?["phase"], "working");
    decide(&mid, "pause", json!({}))?;
    end_independent_turn(lead.clone())?;
    assert_eq!(status(&mid)?["phase"], "paused");
    decide(&mid, "resume", json!({}))?;
    tick()?;
    tick()?;
    let stopped = status(&mid)?;
    assert_eq!(stopped["phase"], "blocked");
    assert_eq!(stopped["lead"]["status"], "done");
    assert_eq!(stopped["lead"]["rev"], 4);
    assert_eq!(stopped["questions"], 3);
    assert_eq!(stopped["fixes"], 0);
    assert_eq!(stopped["needsAnswer"], false);
    assert!(text(&stopped, "reason").contains("三次提问上限"));
    assert_eq!(stopped["questionStop"]["text"], question["text"]);
    for key in ["help", "candidate", "reviewer", "extension"] {
        assert!(stopped[key].is_null(), "{key}");
    }
    let events = stopped["history"].as_array().unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| e["event"] == "question_limit")
            .count(),
        1
    );
    assert!(!events.iter().any(|e| e["event"] == "sealing"));
    assert!(dispatch::next(&store::db()?)?.is_none());
    assert!(decide(&mid, "answer", json!({"text":"越限"})).is_err());
    assert!(decide(&mid, "pickup", json!({})).is_err());
    decide(&mid, "pause", json!({}))?;
    assert!(decide(&mid, "submit", json!({"name":"case.md","text":"换版绕过"})).is_err());
    decide(&mid, "resume", json!({}))?;
    tick()?;
    assert_eq!(status(&mid)?["phase"], "blocked");
    decide(&mid, "rework", json!({"text":"主控已核查，保留兼容方案"}))?;
    // There is still budget to replace the attachment. Pausing must not
    // allow an already queued instruction about A to run with B.
    let check_attachment = |stage: &str| -> Result<()> {
        decide(&mid, "pause", json!({}))?;
        let paused = status(&mid)?;
        assert_eq!(paused["lead"]["status"], stage);
        assert_eq!(paused["fixes"], 1);
        assert_eq!(paused["maxFixes"], 2);
        assert_eq!(paused["submission"], stopped["submission"]);
        assert!(decide(&mid, "submit", json!({"name":"case.md","text":"新材料"})).is_err());
        assert_eq!(status(&mid)?, paused);
        decide(&mid, "resume", json!({}))?;
        Ok(())
    };
    check_attachment("queued")?;
    let resumed = claim("lead")?;
    assert_eq!(resumed.rev, 5);
    assert_eq!(resumed.id, lead.id);
    check_attachment("running")?;
    assert!(resumed.prompt.contains(text(&question, "text")));
    assert!(resumed.prompt.contains("保留兼容方案"));
    let ctx = agent::tool(&resumed, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["fixes"], 1);
    assert_eq!(ctx["questionsRemaining"], 0);
    assert!(ctx["questionStop"].is_null());
    assert_eq!(ctx["submission"]["text"], "原材料");
    let decision = &ctx["controllerAnswer"];
    assert_eq!(decision["action"], "rework");
    assert_eq!(decision["rev"], resumed.rev);
    assert_eq!(
        decision["submissionVersion"],
        stopped["submission"]["version"]
    );
    assert_eq!(decision["question"], question["text"]);
    assert_eq!(decision["text"], "主控已核查，保留兼容方案");
    assert!(decision.get("request").is_none());
    finish_lead(resumed)?;
    report(claim("review")?, "pass", "验证通过", "重新复核")?;
    assert_eq!(status(&mid)?["phase"], "delivered");
    Ok(())
}

fn mixed(outcomes: &[&str]) -> Result<()> {
    let mut lead = claim("lead")?;
    agent::tool(&lead, "forge_mission_context", &id(), &json!({}))?;
    lead.reply = format!("尝试 {}，复测边界值", lead.rev);
    finish_lead(lead)?;
    let mut reviewer = claim("review")?;
    let context = agent::tool(&reviewer, "forge_mission_context", &id(), &json!({}))?;
    assert!(context.get("controllerAnswer").is_none());
    let rows: Vec<_> = outcomes
        .iter()
        .enumerate()
        .map(|(i, s)| {
            json!({"criterion":context["criteria"][i],"status":s,"actual":format!("检查 {}",id()),
            "evidence":format!("用例 {}",i+1)})
        })
        .collect();
    agent::tool(&reviewer, "forge_verdict", &id(), &json!({"checks":rows}))?;
    reviewer.status = "done".into();
    store::save(&store::db()?, &mut reviewer)?;
    tick()
}

#[test]
fn progress_and_stagnation_diverge_at_the_same_budget_even_with_new_wording() -> Result<()> {
    for progress in [true, false] {
        let mid = setup(json!({"mode":"copy","maxFixes":5}))?;
        mixed(&["fail", "fail"])?;
        let first = status(&mid)?;
        assert_eq!(first["phase"], "working");
        assert_eq!(first["fixes"], 1);
        assert_eq!(first["reviewDecisions"][0]["action"], "repair");
        mixed(&["fail", "fail"])?;
        assert_eq!(status(&mid)?["fixes"], 2);
        mixed(&[if progress { "pass" } else { "fail" }, "fail"])?;
        let s = status(&mid)?;
        let last = &s["reviewDecisions"][2];
        assert_eq!(last["remaining"], 3);
        assert_eq!(last["unchanged"], false);
        if progress {
            assert_eq!(last["gained"], json!([1]));
            assert_eq!(last["flat"], 0);
            assert_eq!(s["phase"], "working");
            assert_eq!(s["fixes"], 3);
            assert!(s["help"].is_null());
            mixed(&["fail", "fail"])?;
            let regressed = status(&mid)?;
            assert_eq!(regressed["reviewDecisions"][3]["lost"], json!([1]));
            assert_eq!(regressed["help"]["remaining"], 2);
        } else {
            assert_eq!(last["flat"], 2);
            assert_eq!(last["repeated"], json!([1, 2]));
            assert_eq!(last["action"], "ask");
            assert_eq!(s["phase"], "blocked");
            assert_eq!(s["fixes"], 2);
            assert_eq!(s["help"]["remaining"], 3);
            assert_eq!(s["reviewDecisions"][0]["attempt"], "尝试 1，复测边界值");
            assert_eq!(s["reviewDecisions"][1]["issues"][1]["evidence"], "用例 2");
            assert!(!text(&s["help"], "request").is_empty());
            assert!(s["extension"].is_null());
            let request = advise(&s);
            let receipt = execute(&request)?;
            assert_eq!(receipt["fixes"], 3);
            let lead = claim("lead")?;
            assert_eq!(lead.id, s["lead"]["id"]);
            let ctx = agent::tool(&lead, "forge_mission_context", &id(), &json!({}))?;
            assert_eq!(ctx["reviewFeedback"]["checks"], s["checks"]);
            assert_eq!(ctx["controllerAnswer"]["text"], request["text"]);
            finish_lead(lead)?;
            report(claim("review")?, "pass", "修好", "用例")?;
            assert_eq!(status(&mid)?["phase"], "delivered");
            assert_eq!(execute(&request)?, receipt);
        }
    }
    Ok(())
}

#[test]
fn last_slot_is_reserved_for_an_exact_reproduction_but_new_evidence_can_progress() -> Result<()> {
    for repeated in [true, false] {
        let mid = setup(json!({}))?;
        round(if repeated { "fail" } else { "untested" }, "空输入返回 500")?;
        round("fail", "空输入返回 500")?;
        let s = status(&mid)?;
        assert_eq!(s["reviewDecisions"][1]["unchanged"], false);
        assert_eq!(s["reviewDecisions"][1]["reproduced"], repeated);
        if repeated {
            assert_eq!(s["help"]["remaining"], 1);
            assert_eq!(s["fixes"], 1);
            assert_eq!(s["phase"], "blocked");
        } else {
            assert_eq!(s["phase"], "working");
            assert_eq!(s["reviewDecisions"][1]["newlyTested"], json!([1]));
        }
    }
    Ok(())
}

#[test]
fn an_old_pending_question_can_be_answered_then_new_review_advice_keeps_long_checks() -> Result<()>
{
    let criteria: Vec<_> = (1..=16).map(|n| format!("条件 {n}")).collect();
    let mid = setup(json!({"releaseRules":{"criteria":criteria}}))?;
    let mut lead = claim("lead")?;
    agent::tool(
        &lead,
        "forge_message",
        &id(),
        &json!({"needsAnswer":true,"text":"请选择输入"}),
    )?;
    lead.status = "done".into();
    let c = store::db()?;
    store::save(&c, &mut lead)?;
    tick()?;
    // preview.5 has no controller_answer and no review_decision events.
    let body: String = c.query_row("SELECT body FROM missions WHERE id=?", [&mid], |r| r.get(0))?;
    assert!(!body.contains("controller_answer"));
    assert_eq!(status(&mid)?["help"]["kind"], "lead");
    decide(&mid, "answer", json!({"text":"旧格式"}))?;
    let lead = claim("lead")?;
    assert_eq!(lead.rev, 2);
    assert_eq!(
        agent::tool(&lead, "forge_mission_context", &id(), &json!({}))?["controllerAnswer"]["text"],
        "旧格式"
    );
    finish_lead(lead)?;
    let checks = report(
        claim("review")?,
        "blocked",
        &"甲".repeat(670),
        &"乙".repeat(670),
    )?;
    assert!(checks.to_string().len() > 58000);
    let mut q = advise(&status(&mid)?);
    q["text"] = json!("主控意见".repeat(675));
    assert_eq!(execute(&q)?["fixes"], 1);
    let m = load(&c, &mid)?;
    for _ in 0..101 {
        log(&c, &m, "message", json!({"text":"稍后"}))?;
    }
    let w = claim("lead")?;
    assert_eq!(w.rev, 3);
    let ctx = agent::tool(&w, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["reviewFeedback"]["checks"], checks);
    assert_eq!(ctx["controllerAnswer"]["text"], q["text"]);
    assert_eq!(ctx["controllerAnswer"]["rev"], w.rev);
    assert_eq!(ctx["controllerAnswer"]["seq"], q["seq"]);
    assert!(ctx["pendingQuestion"].is_null());
    assert!(w.prompt.contains("controllerAnswer"));
    assert!(!w.prompt.contains("截断"));
    Ok(())
}

#[test]
fn unchanged_candidate_or_repeated_missing_proof_preserves_last_repair() -> Result<()> {
    for outcome in ["fail", "untested"] {
        let mid = setup(json!({}))?;
        round(outcome, "首次未通过")?;
        if outcome == "fail" {
            let mut w = claim("lead")?;
            w.digest = text(&workspace::measure(&w)?, "digest").into();
            w.status = "done".into();
            let mut c = store::db()?;
            store::save(&c, &mut w)?;
            tick()?;
            engine::run(&engine::next_on(&mut c)?.unwrap())?;
            tick()?;
            report(claim("review")?, outcome, "未见改善", "第二份报告")?;
        } else {
            round(outcome, "还是没有证据")?;
        }
        let s = status(&mid)?;
        assert_eq!(s["help"]["remaining"], 1);
        assert_eq!(s["reviewDecisions"][1]["unchanged"], outcome == "fail");
        assert_eq!(execute(&advise(&s))?["fixes"], 2);
        round("blocked", "仍需要决定")?;
        let end = status(&mid)?;
        assert_eq!(end["reason"], extension::EXHAUSTED);
        assert_eq!(end["extension"]["maxAdd"], 3);
        assert!(end["help"].is_null());
        assert!(execute(&advise(&end)).is_err());
    }
    Ok(())
}

#[test]
fn busy_external_owner_returns_later_without_losing_own_work_or_review() -> Result<()> {
    let mid = setup(json!({"peer":true,"owner":"external","mode":"copy"}))?;
    let token = decide(&mid, "bind", json!({}))?["token"].clone();
    decide(
        &mid,
        "submit",
        json!({"token":token,"name":"input.md","text":"外部原件"}),
    )?;
    mixed(&["blocked", "pass"])?;
    let first = status(&mid)?;
    assert_eq!(first["fixes"], 0);
    assert_eq!(first["help"]["kind"], "review");
    assert_eq!(first["help"]["canAnswer"], true);
    assert_eq!(first["help"]["remaining"], 2);
    assert_eq!(first["help"]["cost"], 1);
    assert_eq!(first["help"]["owner"], "external");
    assert_eq!(first["questions"], 1);
    assert_eq!(first["checks"][0]["evidence"], "用例 1");
    let original = store::load(&store::db()?, text(&first["lead"], "id"))?;
    let mut request = advise(&first);
    request["token"] = token.clone();
    decide(&mid, "post", json!({"token":token,"text":"忙完再处理"}))?;
    for action in ["answer", "rework", "approve", "pickup"] {
        assert!(
            decide(
                &mid,
                action,
                json!({"token":token,"text":"不替代决定","confirm":true,
            "seq":request["seq"]})
            )
            .is_err()
        );
    }
    assert!(execute(&extend(&first, 1)).is_err());
    decide(&mid, "pause", json!({"token":token}))?;
    assert!(
        decide(
            &mid,
            "submit",
            json!({"token":token,"name":"new.md","text":"代答"})
        )
        .is_err()
    );
    assert!(execute(&advise(&status(&mid)?)).is_err());
    decide(&mid, "resume", json!({"token":token}))?;
    assert!(execute(&request).is_err());
    // Unrelated work can take the only ticket. Reopening the database and
    // ticking again must not generate another question or a follow.
    {
        let c = store::db()?;
        let m = load(&c, &mid)?;
        for _ in 0..101 {
            log(&c, &m, "message", json!({"text":"普通留言"}))?;
        }
    }
    tick()?;
    tick()?;
    let other = execute(&json!({"cmd":"mission_new","mode":"lab","op":id()}))?;
    round("pass", "无关任务独立交还")?;
    assert_eq!(status(text(&other, "id"))?["phase"], "delivered");
    let s = decide(&mid, "status", json!({"token":token}))?;
    assert_eq!(s["help"], first["help"]);
    assert_eq!(s["reviewDecisions"], first["reviewDecisions"]);
    assert_eq!(s["submission"], first["submission"]);
    assert_eq!(s["questions"], 1);
    request["epoch"] = s["epoch"].clone();
    let receipt = execute(&request)?;
    assert_eq!(receipt["rev"], 2);
    assert_eq!(receipt["fixes"], 1);
    assert_eq!(execute(&request)?, receipt);
    assert!(execute(&advise(&s)).is_err());
    let mut conflict = request.clone();
    conflict["text"] = json!("其他答复");
    assert!(execute(&conflict).is_err());
    let c = store::db()?;
    for _ in 0..25 {
        log(&c, &load(&c, &mid)?, "message", json!({"text":"普通消息"}))?;
    }
    let lead = claim("lead")?;
    assert_eq!(lead.thread, original.thread);
    assert_eq!(lead.previous, original.turn);
    assert_eq!(lead.path, original.path);
    assert_eq!(lead.change_scope, original.change_scope);
    assert!(lead.prompt.contains(text(&request, "text")));
    assert!(dispatch::next(&c)?.is_none());
    let ctx = agent::tool(&lead, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["submission"]["text"], "外部原件");
    assert_eq!(ctx["controllerAnswer"]["from"], "external");
    assert_eq!(ctx["controllerAnswer"]["text"], request["text"]);
    assert_eq!(ctx["reviewFeedback"]["checks"], s["checks"]);
    assert_eq!(ctx["reviewFeedback"]["seq"], request["seq"]);
    assert!(
        ctx["history"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["event"] == "message")
    );
    finish_lead(lead)?;
    assert_eq!(status(&mid)?["phase"], "reviewing");
    let checks = report(claim("review")?, "pass", "通过", "实测")?;
    let ready = status(&mid)?;
    assert_eq!(ready["phase"], "ready");
    assert_ne!(ready["candidate"]["seq"], request["seq"]);
    assert_eq!(ready["submission"], s["submission"]);
    assert!(ready["help"].is_null());
    let end = decide(
        &mid,
        "approve",
        json!({"token":token,"seq":ready["candidate"]["seq"],
        "confirm":true,"checks":checks}),
    )?;
    assert_eq!(end["phase"], "delivered");
    Ok(())
}

#[test]
fn peer_cannot_decide_and_revoke_rebind_cancel_invalidate_old_decisions() -> Result<()> {
    let mid = setup(json!({"peer":true}))?;
    let peer = decide(&mid, "bind", json!({}))?;
    decide(
        &mid,
        "submit",
        json!({"token":peer["token"],"name":"case.md","text":"材料"}),
    )?;
    round("blocked", "请指定输入")?;
    let stale = advise(&status(&mid)?);
    let view = decide(&mid, "status", json!({"token":peer["token"]}))?;
    assert_eq!(view["help"]["canAnswer"], false);
    let mut foreign = stale.clone();
    foreign["token"] = peer["token"].clone();
    assert!(execute(&foreign).is_err());
    decide(&mid, "pause", json!({}))?;
    decide(&mid, "handoff", json!({"confirm":true}))?;
    let binding = decide(&mid, "bind", json!({}))?;
    decide(&mid, "resume", json!({}))?;
    let s = status(&mid)?;
    assert_eq!(s["help"]["owner"], "external");
    assert_eq!(s["help"]["seq"], stale["seq"]);
    assert!(execute(&stale).is_err());
    foreign["epoch"] = s["epoch"].clone();
    assert!(execute(&foreign).is_err());
    foreign["token"] = binding["token"].clone();
    decide(&mid, "revoke", json!({}))?;
    assert!(execute(&foreign).is_err());
    assert!(execute(&advise(&status(&mid)?)).is_err());
    decide(&mid, "resume", json!({}))?;
    let s = status(&mid)?;
    foreign["epoch"] = s["epoch"].clone();
    assert!(execute(&foreign).is_err());
    assert_eq!(s["help"]["owner"], "codex");
    let current = advise(&s);
    decide(&mid, "cancel", json!({}))?;
    assert!(execute(&current).is_err());
    assert!(status(&mid)?["help"].is_null());
    assert!(dispatch::next(&store::db()?)?.is_none());
    Ok(())
}

#[test]
fn delayed_advice_revalidates_files_report_and_rollback_before_dispatch() -> Result<()> {
    let mid = setup(json!({"mode":"copy","peer":true}))?;
    decide(&mid, "submit", json!({"name":"case.md","text":"附件"}))?;
    round("blocked", "需裁决")?;
    let s = status(&mid)?;
    let q = advise(&s);
    let c = store::db()?;
    for (key, value) in [
        ("seq", json!(123456)),
        ("text", json!(" ")),
        ("add", json!(1)),
        ("confirm", json!(true)),
        ("name", json!("case.md")),
    ] {
        let mut wrong = q.clone();
        wrong[key] = value;
        assert!(execute(&wrong).is_err());
    }
    let folder = PathBuf::from(text(&s["candidate"], "path"));
    for path in [
        folder.join("project/result.txt"),
        folder.join("peer/case.md"),
        PathBuf::from(text(&s["lead"], "path")).join("result.txt"),
    ] {
        let original = fs::read(&path)?;
        fs::write(&path, "被改动")?;
        assert!(execute(&q).is_err());
        fs::write(&path, original)?;
    }
    for sql in [
        "UPDATE works SET body=json_set(body,'$.status','unknown') WHERE json_extract(body,'$.duty')='review'",
        "UPDATE mission_log SET body=json_set(body,'$.data.seq',22222) WHERE json_extract(body,'$.event')='review_report'",
        "DELETE FROM mission_log WHERE json_extract(body,'$.event')='blocked'",
    ] {
        let tx = c.unchecked_transaction()?;
        tx.execute(sql, [])?;
        assert!(extension::prepare(&tx, &load(&tx, &mid)?, &q).is_err());
    }
    c.execute_batch("CREATE TRIGGER deny_receipt BEFORE INSERT ON mission_ops BEGIN SELECT RAISE(ABORT,'rollback'); END;")?;
    assert!(execute(&q).is_err());
    c.execute_batch("DROP TRIGGER deny_receipt;")?;
    assert_eq!(status(&mid)?, s);
    assert!(dispatch::next(&c)?.is_none());
    assert_eq!(execute(&q)?["fixes"], 1);
    Ok(())
}

#[test]
fn simultaneous_advice_is_once_and_replay_rechecks_token() -> Result<()> {
    let mid = setup(json!({"owner":"external"}))?;
    let token = decide(&mid, "bind", json!({}))?["token"].clone();
    round("blocked", "请裁决")?;
    let s = status(&mid)?;
    let local = advise(&s);
    let mut remote = advise(&s);
    remote["token"] = token;
    remote["text"] = json!("从文件末尾复现");
    let path = root();
    let gate = std::sync::Barrier::new(2);
    let run = |q: &Value| {
        TEST_ROOT.set(Some(path.clone()));
        gate.wait();
        execute(q)
    };
    let (a, b) = std::thread::scope(|scope| {
        let a = scope.spawn(|| run(&local));
        let b = scope.spawn(|| run(&remote));
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_ne!(a.is_ok(), b.is_ok());
    let winner = if a.is_ok() { &local } else { &remote };
    assert_eq!(execute(winner)?, a.or(b)?);
    assert_eq!(status(&mid)?["fixes"], 1);
    let w = claim("lead")?;
    assert_eq!(w.rev, 2);
    assert!(w.prompt.contains(text(winner, "text")));
    assert!(dispatch::next(&store::db()?)?.is_none());
    decide(&mid, "revoke", json!({}))?;
    assert!(execute(&remote).is_err());
    Ok(())
}

#[test]
fn lead_question_and_peer_submission_are_independent_and_share_the_question_bound() -> Result<()> {
    let mid = setup(json!({"peer":true,"owner":"external","maxFixes":5}))?;
    let token = decide(&mid, "bind", json!({}))?["token"].clone();
    let mut w = claim("lead")?;
    let ask = json!({"needsAnswer":true,"text":"实测输入两种格式，需选哪种？"});
    agent::tool(&w, "forge_message", &id(), &ask)?;
    assert!(agent::tool(&w, "forge_message", &id(), &ask).is_err());
    assert_eq!(status(&mid)?["help"]["canAnswer"], false);
    assert_eq!(
        agent::tool(&w, "forge_mission_context", &id(), &json!({}))?["pendingQuestion"]["request"],
        ask["text"]
    );
    w.reply = "已完成不依赖输入的模块".into();
    w.status = "done".into();
    store::save(&store::db()?, &mut w)?;
    tick()?;
    let before = status(&mid)?;
    assert_eq!(before["help"]["kind"], "lead");
    assert_eq!(before["help"]["attempt"], w.reply);
    let old = json!({"cmd":"mission","action":"answer","id":mid,"epoch":before["epoch"],
        "token":token,"op":id(),"text":"使用第一种"});
    decide(
        &mid,
        "submit",
        json!({"token":token,"name":"fixture.md","text":"交付的材料"}),
    )?;
    assert!(execute(&old).is_err());
    let after = status(&mid)?;
    assert_eq!(after["help"], before["help"]);
    assert!(execute(&advise(&after)).is_err());
    assert!(
        decide(
            &mid,
            "answer",
            json!({"token":token,"name":"fake.md","text":"交付"})
        )
        .is_err()
    );
    assert!(dispatch::next(&store::db()?)?.is_none());
    let mut q = old;
    q["epoch"] = after["epoch"].clone();
    let receipt = execute(&q)?;
    assert_eq!(execute(&q)?, receipt);
    let lead = claim("lead")?;
    let ctx = agent::tool(&lead, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["submission"]["text"], "交付的材料");
    assert_eq!(ctx["controllerAnswer"]["text"], "使用第一种");
    assert_eq!(ctx["fixes"], 0);
    finish_lead(lead)?;
    for n in 2..=3 {
        report(claim("review")?, "blocked", "需新决定", "依据")?;
        let s = status(&mid)?;
        assert_eq!(s["help"]["id"], n);
        assert_eq!(execute(&advise(&s))?["fixes"], n - 1);
        finish_lead(claim("lead")?)?;
    }
    report(claim("review")?, "blocked", "仍需决定", "依据")?;
    let stop = status(&mid)?;
    assert_eq!(stop["phase"], "blocked");
    assert_eq!(stop["fixes"], 2);
    assert_eq!(stop["questions"], 3);
    assert!(stop["help"].is_null());
    assert!(stop["extension"].is_null());
    assert!(execute(&advise(&stop)).is_err());
    assert!(dispatch::next(&store::db()?)?.is_none());
    let rework = json!({"cmd":"mission","action":"rework","id":mid,"token":token,
        "epoch":stop["epoch"],"op":id(),"text":"沿用已交材料，补测旧格式"});
    let sealed = PathBuf::from(text(&stop["candidate"], "path")).join("project/result.txt");
    let original = fs::read(&sealed)?;
    fs::write(&sealed, "已改变")?;
    assert!(execute(&rework).is_err());
    assert_eq!(status(&mid)?, stop);
    fs::write(&sealed, original)?;
    let receipt = execute(&rework)?;
    assert_eq!(receipt["fixes"], 3);
    assert_eq!(receipt, execute(&rework)?);
    decide(&mid, "pause", json!({"token":token}))?;
    assert!(
        decide(
            &mid,
            "submit",
            json!({"token":token,"name":"fixture.md","text":"新版本"})
        )
        .is_err()
    );
    decide(&mid, "resume", json!({"token":token}))?;
    let resumed = claim("lead")?;
    let context = agent::tool(&resumed, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(context["reviewFeedback"]["checks"], stop["checks"]);
    assert_eq!(context["submission"]["text"], "交付的材料");
    assert_eq!(context["controllerAnswer"]["text"], rework["text"]);
    assert_eq!(context["controllerAnswer"]["stop"], stop["questionStop"]);
    assert_eq!(context["questionsRemaining"], 0);
    decide(&mid, "revoke", json!({}))?;
    assert!(execute(&q).is_err());
    Ok(())
}

#[test]
fn delayed_lead_answer_checks_saved_work_before_consuming_the_request() -> Result<()> {
    let mid = setup(json!({"mode":"copy","peer":true,"owner":"external"}))?;
    let token = decide(&mid, "bind", json!({}))?["token"].clone();
    decide(
        &mid,
        "submit",
        json!({"token":token,"name":"input.md","text":"输入 A"}),
    )?;
    let lead = claim("lead")?;
    agent::tool(&lead, "forge_mission_context", &id(), &json!({}))?;
    agent::tool(
        &lead,
        "forge_message",
        &id(),
        &json!({"needsAnswer":true,"text":"使用哪一版？"}),
    )?;
    end_independent_turn(lead.clone())?;
    let pending = status(&mid)?;
    let q = json!({"cmd":"mission","action":"answer","id":mid,"epoch":pending["epoch"],
        "token":token,"op":id(),"text":"保留已完成的部分，按 A 补齐"});
    let saved = store::load(&store::db()?, &lead.id)?;
    assert!(!saved.digest.is_empty());
    let result = PathBuf::from(&lead.path).join("result.txt");
    let base = lead.dir().join("base.json");
    let attachment = PathBuf::from(text(&pending["submission"], "path"));
    for file in [&result, &base, &attachment] {
        let original = fs::read(file)?;
        fs::write(file, "等待期间改变")?;
        assert!(execute(&q).is_err(), "{}", file.display());
        assert!(decide(&mid, "answer", json!({"text":"本机也需核验"})).is_err());
        assert_eq!(status(&mid)?, pending);
        let c = store::db()?;
        let unchanged = store::load(&c, &lead.id)?;
        assert_eq!(unchanged.rev, saved.rev);
        assert_eq!(unchanged.digest, saved.digest);
        assert!(prior(&c, text(&q, "op"), &hash(q.to_string()))?.is_none());
        assert!(dispatch::next(&c)?.is_none());
        fs::write(file, original)?;
    }
    let receipt = execute(&q)?;
    assert_eq!(execute(&q)?, receipt);
    let resumed = claim("lead")?;
    assert_eq!(
        (resumed.rev, &resumed.thread, &resumed.previous),
        (2, &lead.thread, &lead.turn)
    );
    let ctx = agent::tool(&resumed, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["fixes"], 0);
    assert_eq!(ctx["controllerAnswer"]["text"], q["text"]);
    assert_eq!(ctx["controllerAnswer"]["digest"], saved.digest);
    assert_eq!(fs::read_to_string(result)?, "已保存独立部分");
    assert!(dispatch::next(&store::db()?)?.is_none());
    Ok(())
}

#[test]
fn queued_lead_answer_rechecks_the_copy_before_starting_the_next_turn() -> Result<()> {
    let mid = setup(json!({}))?;
    let lead = claim("lead")?;
    agent::tool(
        &lead,
        "forge_message",
        &id(),
        &json!({"needsAnswer":true,"text":"沿用旧版？"}),
    )?;
    end_independent_turn(lead.clone())?;
    decide(&mid, "answer", json!({"text":"保留原成果"}))?;
    let result = PathBuf::from(&lead.path).join("result.txt");
    fs::write(&result, "排队期间变化")?;
    let queued = engine::next_on(&mut store::db()?)?.context("原工作没有排队")?;
    assert_eq!(queued.rev, 2);
    let error = workspace::prepare(&queued).unwrap_err();
    assert!(error.to_string().contains("副本"));
    assert!(!queued.dir().join("start-2.json").exists());
    engine::break_run(&queued, &error.to_string())?;
    tick()?;
    assert_eq!(status(&mid)?["phase"], "blocked");
    assert!(dispatch::next(&store::db()?)?.is_none());
    assert!(decide(&mid, "rework", json!({"text":"重试"})).is_err());
    assert_eq!(status(&mid)?["fixes"], 0);
    fs::write(&result, "已保存独立部分")?;
    decide(&mid, "rework", json!({"text":"现场已恢复，按答复接续"}))?;
    assert_eq!(claim("lead")?.rev, 3);
    assert_eq!(status(&mid)?["fixes"], 1);
    Ok(())
}

#[test]
fn first_scoped_copy_after_a_preparation_interruption_can_resume() -> Result<()> {
    for external in [false, true] {
        let mid = setup(json!({"mode":"copy","owner":if external {"external"} else {"codex"}}))?;
        let mut c = store::db()?;
        let first = engine::next_on(&mut c)?.context("缺少首轮")?;
        assert_eq!(first.status, "starting");
        assert_eq!(first.rev, 1);
        assert!(first.change_scope.is_some() && !first.sent);
        assert!(!first.dir().join("base.json").exists());
        engine::break_run(&first, "领取后、创建副本前中断")?;
        tick()?;
        let failed = status(&mid)?;
        assert_eq!(failed["phase"], "blocked");
        assert_eq!(failed["lead"]["status"], "failed");
        assert!(dispatch::next(&c)?.is_none());
        decide(&mid, "rework", json!({"text":"核实尚未施工，按原要求开始"}))?;

        // No thread could have been created in the interrupted first turn.
        let mut lead = engine::next_on(&mut c)?.context("退修未排队")?;
        assert_eq!((&lead.id, lead.rev), (&first.id, 2));
        assert!(lead.thread.is_empty() && lead.previous.is_empty());
        workspace::prepare(&lead)?;
        let scope_revs = || -> Result<Vec<u64>> {
            let mut stmt = c.prepare(
                "SELECT rev FROM events WHERE work=? AND kind='scope.bound' ORDER BY seq",
            )?;
            Ok(stmt
                .query_map([&first.id], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?)
        };
        assert_eq!(scope_revs()?, vec![2]);
        lead.thread = id();
        lead.turn = id();
        lead.status = "running".into();
        lead.sent = true;
        store::save(&c, &mut lead)?;
        agent::tool(
            &lead,
            "forge_message",
            &id(),
            &json!({"needsAnswer":true,"text":"要保留兼容输入吗？"}),
        )?;
        end_independent_turn(lead.clone())?;
        let mut args = json!({"text":"保留旧格式"});
        if external {
            args["token"] = decide(&mid, "bind", json!({}))?["token"].clone();
        }
        let pending = status(&mid)?;
        assert_eq!(pending["help"]["canAnswer"], true);
        assert_eq!(pending["help"]["rev"], 2);
        assert_eq!(pending["fixes"], 1);
        let mut other_scope = lead.clone();
        other_scope.change_scope =
            scope::Scope::from_request(&json!({"changeScope":{"files":["original.txt"]}}))?;
        assert!(workspace::measure(&other_scope).is_err());
        let base = lead.dir().join("base.json");
        let original = fs::read(&base)?;
        // A different well-formed manifest must not become the new baseline.
        fs::write(&base, b"{}")?;
        assert!(workspace::measure(&lead).is_err());
        assert!(decide(&mid, "answer", args.clone()).is_err());
        assert_eq!(status(&mid)?, pending);
        assert!(dispatch::next(&c)?.is_none());
        fs::write(&base, &original)?;
        let receipt = decide(&mid, "answer", args)?;
        assert_eq!(receipt["rev"], 3);
        assert_eq!(receipt["fixes"], 1);
        let next = claim("lead")?;
        assert_eq!(next.thread, lead.thread);
        assert_eq!(next.previous, lead.turn);
        assert_eq!(next.change_scope, first.change_scope);
        assert_eq!(fs::read(&base)?, original);
        assert_eq!(scope_revs()?, vec![2]);
        let ctx = agent::tool(&next, "forge_mission_context", &id(), &json!({}))?;
        assert_eq!(ctx["controllerAnswer"]["text"], "保留旧格式");
        finish_lead(next)?;
        report(claim("review")?, "pass", "符合", "核对 result.txt")?;
        assert_eq!(
            status(&mid)?["phase"],
            if external { "ready" } else { "delivered" }
        );
    }
    Ok(())
}

#[test]
fn a_missing_scoped_copy_or_a_later_binding_cannot_replace_the_original() -> Result<()> {
    let mid = setup(json!({"mode":"copy"}))?;
    let mut c = store::db()?;
    let mut w = engine::next_on(&mut c)?.context("缺少施工轮次")?;
    workspace::prepare(&w)?;
    engine::break_run(&w, "已建副本，尚未发送")?;
    tick()?;
    let blocked = status(&mid)?;
    let base = w.dir().join("base.json");
    let original = fs::read(&base)?;
    fs::rename(&base, w.dir().join("saved-base"))?;
    fs::rename(&w.path, w.dir().join("saved-project"))?;
    assert!(decide(&mid, "rework", json!({"text":"不能将丢失误作尚未创建"})).is_err());
    assert_eq!(status(&mid)?, blocked);
    assert!(workspace::prepare(&w).is_err());
    assert!(!base.exists() && !PathBuf::from(&w.path).exists());
    fs::rename(w.dir().join("saved-project"), &w.path)?;
    fs::rename(w.dir().join("saved-base"), &base)?;
    // A later matching record cannot override the original binding.
    w.rev += 1;
    fs::write(&base, b"{}")?;
    store::record(
        &c,
        &w,
        "scope.bound",
        json!({"policy":w.change_scope.as_ref().unwrap().fingerprint(),
        "base":hash(b"{}")}),
    )?;
    assert!(workspace::measure(&w).is_err());
    fs::write(&base, original)?;
    workspace::measure(&w)?;
    Ok(())
}

// Exercise the host's measurement event and Work update, including its
// real error path. File sharing is restricted only on this synthetic copy.
fn default_copy_question(fail_measurement: bool) -> Result<(String, Work, Value)> {
    use std::os::windows::fs::OpenOptionsExt;
    let mid = setup_with_options(json!({"mode":"copy","owner":"external"}))?;
    let token = decide(&mid, "bind", json!({}))?["token"].clone();
    let mut w = claim("lead")?;
    assert!(w.change_scope.is_none());
    w.sent = true;
    store::save(&store::db()?, &mut w)?;
    agent::tool(
        &w,
        "forge_message",
        &id(),
        &json!({"needsAnswer":true,"text":"保留哪份输入？"}),
    )?;
    let path = PathBuf::from(&w.path).join("result.txt");
    fs::write(&path, "已保存独立部分")?;
    let lock = fail_measurement
        .then(|| fs::OpenOptions::new().read(true).share_mode(0).open(&path))
        .transpose()?;
    engine::measure(&w, false)?;
    drop(lock);
    store::edit(&w.id, w.rev, |_, t| {
        t.status = "done".into();
        Ok(())
    })?;
    tick()?;
    let c = store::db()?;
    let saved = store::load(&c, &w.id)?;
    assert_eq!(saved.digest.is_empty(), fail_measurement);
    let kind: String = c.query_row(
        "SELECT kind FROM events WHERE work=? AND rev=? AND kind IN ('files.unavailable','files.measured') ORDER BY seq DESC LIMIT 1",
        params![w.id,w.rev], |r| r.get(0))?;
    assert_eq!(
        kind,
        if fail_measurement {
            "files.unavailable"
        } else {
            "files.measured"
        }
    );
    let pending = status(&mid)?;
    assert_eq!(pending["phase"], "blocked");
    assert_eq!(pending["help"]["request"], "保留哪份输入？");
    let q = json!({"cmd":"mission","action":"answer","id":mid,"epoch":pending["epoch"],
        "op":id(),"token":token,"text":"保留旧版输入"});
    Ok((mid, saved, q))
}

fn assert_pending_unchanged(mid: &str, q: &Value, pending: &Value) -> Result<()> {
    let rejected = execute(q);
    assert!(rejected.is_err(), "不应接续 {rejected:?}");
    assert!(decide(mid, "answer", json!({"text":"本机也需核查"})).is_err());
    let c = store::db()?;
    assert_eq!(&status(mid)?, pending);
    assert!(prior(&c, text(q, "op"), &hash(q.to_string()))?.is_none());
    assert!(dispatch::next(&c)?.is_none());
    Ok(())
}

#[test]
fn failed_measurement_must_not_adopt_the_files_found_at_answer_time() -> Result<()> {
    let (mid, w, q) = default_copy_question(true)?;
    let pending = status(&mid)?;
    let path = PathBuf::from(&w.path).join("result.txt");
    let original = fs::read(&path)?;
    fs::remove_file(&path)?;
    assert_pending_unchanged(&mid, &q, &pending)?;
    fs::write(&path, "等待时替换")?;
    assert_pending_unchanged(&mid, &q, &pending)?;
    fs::write(&path, original)?;
    assert_pending_unchanged(&mid, &q, &pending)?;
    assert_eq!(pending["help"]["canAnswer"], false);
    assert_eq!(pending["help"]["blocker"]["status"], "files.unavailable");
    assert_eq!(pending["help"]["blocker"]["id"], w.id);
    assert_eq!(pending["help"]["blocker"]["rev"], w.rev);
    assert_eq!(pending["fixes"], 0);
    // A recovery scan does not prove what the failed scan would have found.
    engine::measure(&w, true)?;
    assert!(!store::load(&store::db()?, &w.id)?.digest.is_empty());
    assert_pending_unchanged(&mid, &q, &pending)?;
    Ok(())
}

#[test]
fn local_copy_check_binds_the_restoration_without_answering_or_dispatching() -> Result<()> {
    let (mid, w, mut answer) = default_copy_question(true)?;
    let pending = status(&mid)?;
    let remote = decide(&mid, "status", json!({"token":answer["token"]}))?;
    assert_eq!(remote["help"], pending["help"]);
    let inspect = json!({"cmd":"mission","action":"check-copy","id":mid});
    let proof = execute(&inspect)?;
    assert_eq!(proof["files"], 2);
    assert_eq!(proof["failure"], pending["help"]["blocker"]["seq"]);
    assert_eq!(proof["epoch"], pending["epoch"]);
    assert_eq!(proof["work"], w.id);
    assert_eq!(proof["rev"], w.rev);
    let confirm = json!({"cmd":"mission","action":"confirm-copy","id":mid,
        "op":id(),"epoch":proof["epoch"],"check":proof["check"],"confirm":true,
        "text":"对照独立留存记录核实 result.txt 和原文件"});
    for mut req in [inspect.clone(), confirm.clone()] {
        req["token"] = answer["token"].clone();
        assert!(execute(&req).is_err());
    }
    for (field, value) in [
        ("epoch", json!(1)),
        ("check", json!("0".repeat(64))),
        ("confirm", json!(false)),
        ("text", json!(" ")),
    ] {
        let mut invalid = confirm.clone();
        invalid[field] = value;
        assert!(execute(&invalid).is_err());
    }
    let base = w.dir().join("base.json");
    let manifest = fs::read(&base)?;
    fs::write(&base, b"{}")?;
    assert!(execute(&inspect).is_err());
    assert!(execute(&confirm).is_err());
    fs::write(&base, manifest)?;
    let path = PathBuf::from(&w.path).join("result.txt");
    let saved = fs::read(&path)?;
    fs::write(&path, "核查后替换")?;
    assert_ne!(execute(&inspect)?["check"], proof["check"]);
    assert!(execute(&confirm).is_err());
    assert_pending_unchanged(&mid, &answer, &pending)?;
    fs::write(&path, &saved)?;
    let receipt = execute(&confirm)?;
    assert_eq!(receipt, execute(&confirm)?);
    assert!(execute(&inspect).is_err());
    let checked = status(&mid)?;
    assert_eq!(checked["phase"], "blocked");
    assert_eq!(checked["help"]["id"], pending["help"]["id"]);
    assert_eq!(checked["help"]["canAnswer"], true);
    assert_eq!(checked["fixes"], 0);
    assert_eq!(checked["lead"]["rev"], w.rev);
    assert_ne!(checked["epoch"], pending["epoch"]);
    assert!(execute(&answer).is_err());
    assert!(dispatch::next(&store::db()?)?.is_none());
    assert!(store::load(&store::db()?, &w.id)?.digest.is_empty());
    assert!(!w.dir().join("changes-1.json").exists());
    answer["epoch"] = checked["epoch"].clone();
    fs::write(&path, "答复前又改变")?;
    assert_pending_unchanged(&mid, &answer, &checked)?;
    fs::write(&path, saved)?;
    let accepted = execute(&answer)?;
    assert_eq!(execute(&answer)?, accepted);
    assert_eq!(accepted["rev"], 2);
    let next = claim("lead")?;
    assert_eq!(next.thread, w.thread);
    let ctx = agent::tool(&next, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["controllerAnswer"]["digest"], proof["digest"]);
    assert_eq!(ctx["controllerAnswer"]["text"], answer["text"]);
    assert!(dispatch::next(&store::db()?)?.is_none());
    finish_lead(next)?;
    report(claim("review")?, "pass", "已复测", "新轮次计量")?;
    assert_eq!(status(&mid)?["phase"], "ready");
    Ok(())
}

// Legacy unrestricted copies have only files.measured.base to identify
// the original. Remove just the new creation marker from our fixture.
fn legacy_measured_copy() -> Result<(String, Work, Value)> {
    let (mid, w, q) = default_copy_question(false)?;
    store::db()?.execute(
        "DELETE FROM events WHERE work=? AND kind='copy.bound'",
        [&w.id],
    )?;
    Ok((mid, w, q))
}

#[test]
fn default_copy_checks_the_recorded_base_before_accepting_an_answer() -> Result<()> {
    let (mid, w, q) = legacy_measured_copy()?;
    let pending = status(&mid)?;
    let base = w.dir().join("base.json");
    let original = fs::read(&base)?;
    assert_ne!(original, b"{}");
    fs::write(&base, b"{}")?;
    assert_pending_unchanged(&mid, &q, &pending)?;
    assert!(workspace::measure(&w).is_err());
    fs::write(&base, original)?;
    let receipt = execute(&q)?;
    assert_eq!(receipt, execute(&q)?);
    assert_eq!(receipt["fixes"], 0);
    let next = claim("lead")?;
    assert_eq!((&next.id, next.rev), (&w.id, 2));
    let context = agent::tool(&next, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(context["controllerAnswer"]["digest"], w.digest);
    let measured = workspace::measure(&next)?;
    assert_eq!(measured["changed"], 1);
    assert_eq!(measured["round"]["changed"], 0);
    Ok(())
}

#[test]
fn default_copy_rechecks_the_base_across_follow_and_host_restart() -> Result<()> {
    let (mid, w, q) = legacy_measured_copy()?;
    let receipt = execute(&q)?;
    // Also cover an already queued decision from before copy.bound.
    store::db()?.execute(
        "DELETE FROM events WHERE work=? AND kind='copy.bound'",
        [&w.id],
    )?;
    let base = w.dir().join("base.json");
    let original = fs::read(&base)?;
    fs::write(&base, b"{}")?;
    let next = engine::next_on(&mut store::db()?)?.context("没有接续轮次")?;
    assert!(next.digest.is_empty() && next.rev == 2);
    let error = workspace::prepare(&next).expect_err("排队期间初始清单被替换");
    assert!(!w.dir().join("start-2.json").exists());
    engine::break_run(&next, &error.to_string())?;
    tick()?;
    assert_eq!(execute(&q)?, receipt);
    assert!(decide(&mid, "rework", json!({"text":"仍未恢复"})).is_err());
    assert_eq!(status(&mid)?["fixes"], 0);
    assert!(dispatch::next(&store::db()?)?.is_none());
    fs::write(&base, original)?;
    decide(&mid, "rework", json!({"text":"已恢复原始清单"}))?;
    assert_eq!(claim("lead")?.rev, 3);
    Ok(())
}

#[test]
fn legacy_copy_without_measurement_can_answer_and_pins_its_first_checked_base() -> Result<()> {
    let mid = setup_with_options(json!({"mode":"copy"}))?;
    let mut lead = claim("lead")?;
    let mut c = store::db()?;
    assert_eq!(
        c.execute(
            "DELETE FROM events WHERE work=? AND kind='copy.bound'",
            [&lead.id]
        )?,
        1
    );
    agent::tool(
        &lead,
        "forge_message",
        &id(),
        &json!({"needsAnswer":true,"text":"保留旧格式？"}),
    )?;
    lead.status = "done".into();
    lead.sent = true;
    store::save(&c, &mut lead)?;
    tick()?;
    assert_eq!(status(&mid)?["help"]["canAnswer"], true);
    decide(&mid, "answer", json!({"text":"确定保留"}))?;
    let next = engine::next_on(&mut c)?.context("旧委托应接续")?;
    let base = lead.dir().join("base.json");
    let original = fs::read(&base)?;
    fs::write(&base, b"{}")?;
    assert!(workspace::prepare(&next).is_err());
    assert!(!lead.dir().join("start-2.json").exists());
    fs::write(&base, original)?;
    workspace::prepare(&next)?;
    assert_eq!(status(&mid)?["fixes"], 0);
    Ok(())
}

#[test]
fn two_question_stops_require_separate_pinned_decisions() -> Result<()> {
    let mid = setup(json!({"owner":"external"}))?;
    let token = decide(&mid, "bind", json!({}))?["token"].clone();
    for n in 1..=5 {
        let w = claim("lead")?;
        let msg = format!("事项 {n}");
        agent::tool(
            &w,
            "forge_message",
            &id(),
            &json!({"needsAnswer":true,"text":msg}),
        )?;
        end_independent_turn(w)?;
        if n <= 3 {
            decide(&mid, "answer", json!({"token":token,"text":"继续"}))?;
        } else if n == 4 {
            let a = status(&mid)?;
            assert_eq!(a["questionStop"]["text"], msg);
            decide(
                &mid,
                "rework",
                json!({"token":token,"text":"外部主控已处理事项 4"}),
            )?;
        }
    }
    let b = status(&mid)?;
    assert_eq!(b["questionStop"]["text"], "事项 5");
    assert_eq!(b["fixes"], 1);
    let history = b["history"].as_array().unwrap();
    let a = history
        .iter()
        .find(|e| e["event"] == "rework_decision")
        .unwrap();
    let mut request = json!({"cmd":"mission","id":mid,"action":"rework","op":id(),
        "text":"本机对事项 4 的旧说明"});
    assert!(execute(&request).is_err());
    request["epoch"] = a["data"]["epoch"].clone();
    assert!(request["epoch"].is_u64() && request["epoch"] != b["epoch"]);
    assert!(execute(&request).is_err());
    assert_eq!(status(&mid)?, b);
    assert!(dispatch::next(&store::db()?)?.is_none());
    request["epoch"] = b["epoch"].clone();
    request["text"] = json!("只处理事项 5");
    let receipt = execute(&request)?;
    assert_eq!(receipt["fixes"], 2);
    assert_eq!(execute(&request)?, receipt);
    let next = claim("lead")?;
    let ctx = agent::tool(&next, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["controllerAnswer"]["stop"], b["questionStop"]);
    assert_eq!(ctx["controllerAnswer"]["text"], request["text"]);
    assert!(dispatch::next(&store::db()?)?.is_none());
    Ok(())
}

#[test]
fn confirming_a_failed_measurement_cannot_clear_a_question_stop() -> Result<()> {
    let mid = setup(json!({}))?;
    for _ in 1..=3 {
        let w = claim("lead")?;
        agent::tool(
            &w,
            "forge_message",
            &id(),
            &json!({"needsAnswer":true,"text":"决定输入"}),
        )?;
        end_independent_turn(w)?;
        decide(&mid, "answer", json!({"text":"旧格式"}))?;
    }
    let mut w = claim("lead")?;
    agent::tool(
        &w,
        "forge_message",
        &id(),
        &json!({"needsAnswer":true,"text":"超限事项"}),
    )?;
    let c = store::db()?;
    store::record(&c, &w, "files.unavailable", json!({"error":"模拟收尾中断"}))?;
    w.status = "done".into();
    w.sent = true;
    store::save(&c, &mut w)?;
    tick()?;
    let blocked = status(&mid)?;
    assert_eq!(blocked["reworkBlocker"]["status"], "files.unavailable");
    assert_eq!(blocked["questionStop"]["text"], "超限事项");
    assert!(decide(&mid, "rework", json!({"text":"先退修"})).is_err());
    let proof = execute(&json!({"cmd":"mission","id":mid,"action":"check-copy"}))?;
    let mut confirm = json!({"cmd":"mission","action":"confirm-copy","id":mid,"op":id(),
        "epoch":proof["epoch"],"check":proof["check"],"confirm":true,"text":"已核对本轮没有新增改动"});
    decide(&mid, "pause", json!({}))?;
    decide(&mid, "resume", json!({}))?;
    assert!(execute(&confirm).is_err());
    let current = execute(&json!({"cmd":"mission","id":mid,"action":"check-copy"}))?;
    confirm["epoch"] = current["epoch"].clone();
    assert!(execute(&confirm).is_err());
    confirm["check"] = current["check"].clone();
    execute(&confirm)?;
    tick()?;
    let after = status(&mid)?;
    assert!(after["reworkBlocker"].is_null());
    assert_eq!(after["phase"], "blocked");
    assert_eq!(after["questionStop"], blocked["questionStop"]);
    assert_eq!(after["fixes"], 0);
    assert!(dispatch::next(&c)?.is_none());
    decide(&mid, "rework", json!({"text":"现在才决定"}))?;
    assert_eq!(status(&mid)?["fixes"], 1);
    assert_eq!(claim("lead")?.rev, 5);
    Ok(())
}
