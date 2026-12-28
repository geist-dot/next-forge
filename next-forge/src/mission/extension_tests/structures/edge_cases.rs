use super::*;

// Unlike finish_lead, leave the decision to seal to the next scheduler pass.
fn finish_copy(mut w: Work) -> Result<()> {
    fs::write(PathBuf::from(&w.path).join("result.txt"), "已完成")?;
    w.digest = text(&workspace::measure(&w)?, "digest").into();
    complete(w)
}

#[test]
fn full_builder_cannot_acknowledge_a_risk_before_the_controller_decides() -> Result<()> {
    let mid = setup(json!({"structure":"full"}))?;
    let controller = plan("planning", "核验甲")?;
    check(true)?;
    plan("dispatching", "核验两个入口")?;
    let lead = claim("lead")?;
    agent::tool(
        &lead,
        "forge_message",
        &id(),
        &json!({"text":"只核验了甲","needsAnswer":false}),
    )?;
    tick()?;
    check(true)?;
    let pending = status(&mid)?;
    assert_eq!(pending["supervision"]["stage"], "responding");
    let finding = &pending["supervision"]["finding"]["id"];
    assert!(finding.is_string());
    let action = json!({"findingId":finding,"decision":"采纳","nextAction":"核对乙"});
    assert!(agent::tool(&lead, "forge_response", &id(), &action).is_err());
    assert_eq!(plan("responding", "补验乙")?, controller);
    let ctx = agent::tool(&lead, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["supervision"]["decision"]["verification"], "补验乙");
    assert!(ctx["supervision"]["response"].is_null());
    assert_eq!(
        &status(&mid)?["supervision"]["notice"]["findingId"],
        finding
    );
    let mut stale = action.clone();
    stale["findingId"] = json!("上一条意见");
    assert!(agent::tool(&lead, "forge_response", &id(), &stale).is_err());
    agent::tool(&lead, "forge_response", &id(), &action)?;
    assert_eq!(
        &status(&mid)?["supervision"]["response"]["findingId"],
        finding
    );
    Ok(())
}

#[test]
fn late_risk_at_the_question_limit_keeps_explicit_rework_available() -> Result<()> {
    let mid = setup(json!({"structure":"small"}))?;
    let ask = |w: &Work| {
        agent::tool(
            w,
            "forge_message",
            &id(),
            &json!({"text":"保留两个入口？","needsAnswer":true}),
        )
    };
    for _ in 0..assistance::MAX_QUESTIONS {
        check(false)?;
        let lead = claim("lead")?;
        ask(&lead)?;
        finish_copy(lead)?;
        decide(&mid, "answer", json!({"text":"全部保留"}))?;
    }
    let inspector = claim("inspector")?;
    let lead = claim("lead")?;
    assert_eq!(ask(&lead)?["stopAfterTurn"], true);
    finish_copy(lead)?;
    receipt(&inspector, true)?;
    complete(inspector)?;
    tick()?;
    let blocked = status(&mid)?;
    assert_eq!(blocked["phase"], "blocked");
    assert_eq!(blocked["questionStop"]["text"], "保留两个入口？");
    assert_eq!(blocked["needsAnswer"], false);
    assert!(decide(&mid, "answer", json!({"text":"继续"})).is_err());
    let resumed = decide(&mid, "rework", json!({"text":"保留并验证两个入口"}))?;
    assert_eq!(resumed["fixes"], 1);
    assert_eq!(resumed["phase"], "working");
    Ok(())
}

#[test]
fn replacing_an_attachment_preserves_a_blocked_controller_and_retry() -> Result<()> {
    let mid = setup(json!({"structure":"full","peer":true}))?;
    decide(&mid, "submit", json!({"name":"case.md","text":"第一版"}))?;
    let old = claim("controller")?;
    let original = old.id.clone();
    complete(old)?;
    let blocked = status(&mid)?;
    assert_eq!(blocked["supervision"]["canRetry"], true);
    decide(&mid, "pause", json!({}))?;
    decide(&mid, "submit", json!({"name":"case.md","text":"第二版"}))?;
    decide(&mid, "resume", json!({}))?;
    tick()?;
    let state = status(&mid)?;
    assert_ne!(
        state["submission"]["version"],
        blocked["submission"]["version"]
    );
    assert_eq!(state["phase"], "blocked");
    assert_eq!(state["supervision"]["canRetry"], true);
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    decide(&mid, "retry-supervision", json!({"confirm":true}))?;
    assert_ne!(plan("planning", "核验第二版")?, original);
    Ok(())
}

#[test]
fn finished_builder_needs_inspection_of_the_last_plan_before_sealing() -> Result<()> {
    for inspector_finishes_first in [true, false] {
        let mid = setup(json!({"structure":"small"}))?;
        let inspector = claim("inspector")?;
        let mut lead = claim("lead")?;
        receipt(&inspector, false)?;
        if inspector_finishes_first {
            complete(inspector.clone())?;
        }
        lead.plan = "新增第二个入口的核验".into();
        finish_copy(lead)?;
        if !inspector_finishes_first {
            complete(inspector)?;
        }
        tick()?;
        assert_eq!(status(&mid)?["lead"]["status"], "done");
        let current = claim("inspector")?;
        let ctx = agent::tool(&current, "forge_mission_context", &id(), &json!({}))?;
        assert_eq!(
            ctx["supervision"]["observations"]["plan"],
            "新增第二个入口的核验"
        );
        assert!(engine::next_on(&mut store::db()?)?.is_none());
        receipt(&current, false)?;
        complete(current)?;
        tick()?;
        let publishing = engine::next_on(&mut store::db()?)?.context("补查通过后应封存")?;
        assert_eq!(publishing.status, "publishing");
        assert_eq!(status(&mid)?["lead"]["id"], publishing.id);
    }
    Ok(())
}
