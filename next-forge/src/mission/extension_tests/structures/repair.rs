//! Exercise the real queue through the handoff, not only the role descriptions.
use super::*;

fn rejected(structure: &str, budget: u64, outcome: &str) -> Result<(String, Work, Value)> {
    let mid = setup(
        json!({"mode":"copy","structure":structure,"maxFixes":budget,
        "originalRequest":"无需手动输入即可接管，手动入口仍然可用"}),
    )?;
    if structure == "full" {
        plan("planning", "只检查输入")?;
        check(true)?;
        plan("dispatching", "再检查待命接管")?;
    } else {
        check(false)?;
    }
    let lead = claim("lead")?;
    finish_lead(lead.clone())?;
    let reviewer = claim("review")?;
    assert!(reviewer.profile.contains("可替代的做法"));
    let checks = report(
        reviewer,
        outcome,
        "只验了手动入口",
        "首屏输入通过，待命路径未核对",
    )?;
    Ok((mid, lead, checks))
}

fn pending(mid: &str, checks: &Value) -> Result<(Work, Value)> {
    let view = status(mid)?;
    assert_eq!(view["supervision"]["repairPending"], true);
    assert!(view["supervision"].get("inspectionProgress").is_none());
    assert_eq!(view["fixes"], 1);
    let inspector = claim("inspector")?;
    assert!(inspector.prompt.contains("返工尚未开工"));
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    let context = agent::tool(&inspector, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(context["reviewFeedback"]["checks"], *checks);
    assert_eq!(context["reviewFeedback"]["rev"], 2);
    assert_eq!(context["supervision"]["repairPending"], true);
    assert_eq!(
        context["brief"]["originalRequest"],
        "无需手动输入即可接管，手动入口仍然可用"
    );
    Ok((inspector, context))
}

#[test]
fn repair_risk_reaches_original_builder_after_only_the_required_decision() -> Result<()> {
    for structure in ["small", "full"] {
        let (mid, original, checks) = rejected(structure, 2, "fail")?;
        let (inspector, context) = pending(&mid, &checks)?;
        receipt(&inspector, true)?;
        assert!(engine::next_on(&mut store::db()?)?.is_none());
        complete(inspector)?;
        if structure == "full" {
            assert_eq!(status(&mid)?["supervision"]["repairPending"], true);
            plan("responding", "用户不输入时从主控派活接管")?;
        }
        let view = status(&mid)?;
        assert_eq!(view["supervision"]["repairPending"], false);
        assert_eq!(view["supervision"]["notice"]["status"], "context");
        let worker = claim("lead")?;
        assert_eq!((&worker.thread, worker.rev), (&original.thread, 2));
        assert!(worker.prompt.starts_with("返工前发现风险"));
        let next = agent::tool(&worker, "forge_mission_context", &id(), &json!({}))?;
        assert_eq!(next["reviewFeedback"], context["reviewFeedback"]);
        let finding = &next["supervision"]["finding"];
        assert_eq!(finding["status"], "risk");
        if structure == "full" {
            assert_eq!(next["supervision"]["decision"]["findingId"], finding["id"]);
            assert_eq!(
                next["supervision"]["decision"]["verification"],
                "用户不输入时从主控派活接管"
            );
        } else {
            assert!(next["supervision"]["decision"].is_null());
        }
        agent::tool(
            &worker,
            "forge_response",
            &id(),
            &json!({"findingId":finding["id"],
            "decision":"补查未覆盖的原始用法","nextAction":"分别复核待命接管和手动操作"}),
        )?;
        finish_lead(worker)?;
        let review = claim("review")?;
        let clean = agent::tool(&review, "forge_mission_context", &id(), &json!({}))?;
        assert!(clean.get("supervision").is_none() && clean.get("reviewFeedback").is_none());
        report(review, "pass", "两入口已核对", "result.txt")?;
        let end = status(&mid)?;
        assert_eq!(end["phase"], "delivered");
        assert_eq!(end["fixes"], 1);
    }
    Ok(())
}

#[test]
fn failed_precheck_cannot_unlock_or_charge_twice_after_budget_extension() -> Result<()> {
    let (mid, _, checks) = rejected("small", 0, "fail")?;
    let q = extend(&status(&mid)?, 1);
    let first = execute(&q)?;
    assert_eq!(execute(&q)?, first);
    let (inspector, ctx) = pending(&mid, &checks)?;
    assert!(ctx.get("controllerAnswer").is_none());
    complete(inspector)?;
    let blocked = status(&mid)?;
    assert_eq!(blocked["supervision"]["canRetry"], true);
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    decide(&mid, "retry-supervision", json!({"confirm":true}))?;
    let (retry, again) = pending(&mid, &checks)?;
    assert_eq!(again["reviewFeedback"], ctx["reviewFeedback"]);
    receipt(&retry, false)?;
    complete(retry)?;
    let next = claim("lead")?;
    assert_eq!(next.rev, 2);
    assert!(!next.prompt.contains("返工前发现风险"));
    assert_eq!(status(&mid)?["fixes"], 1);
    Ok(())
}

#[test]
fn review_conflict_waits_for_owner_and_passes_the_choice_to_the_inspector() -> Result<()> {
    let (mid, _, checks) = rejected("small", 2, "blocked")?;
    let state = status(&mid)?;
    assert_eq!(state["phase"], "blocked");
    assert_eq!(state["fixes"], 0);
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    let choice = "保留待命，手动入口按需打开";
    decide(
        &mid,
        "advise",
        json!({"seq":state["help"]["seq"],"text":choice}),
    )?;
    let (inspector, ctx) = pending(&mid, &checks)?;
    assert_eq!(ctx["controllerAnswer"]["text"], choice);
    receipt(&inspector, false)?;
    complete(inspector)?;
    assert_eq!(claim("lead")?.rev, 2);
    Ok(())
}
