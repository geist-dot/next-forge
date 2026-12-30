//! Exercise the real scheduler and sealed candidates. Only model replies and
//! the past timestamps of the isolated fixture are synthetic.
use super::*;

fn context(w: &Work) -> Result<Value> {
    agent::tool(w, "forge_mission_context", &id(), &json!({}))
}
fn first() -> Value {
    json!({"status":"risk","evidence":"原要求涉及两个实际入口，目前没有第二入口的验证证据","check":"核实第二入口是否保留原件"})
}
fn direction() -> Value {
    json!({"plan":"保留原件，按两个入口施工","verification":"分别检查两个入口","reason":"核对原要求与旧方案后仍需补查第二入口"})
}
fn audit(w: &Work, outcome: &str) -> Result<Value> {
    agent::tool(
        w,
        "forge_route_audit",
        &id(),
        &json!({"outcome":outcome,"evidence":"对照目标与两份记录，原先缺少的验证已有独立材料可核查","action":"检查两个入口，核实原件未改变"}),
    )
}
fn join(w: &Work) -> Result<Value> {
    assess(w, "clear")
}
fn assess(w: &Work, outcome: &str) -> Result<Value> {
    assert!(w.profile.contains("forge_first_check") && !w.writable());
    let (name, args) = if w.duty == "inspector" {
        (
            "forge_inspection",
            json!({"status":"clear","evidence":"已对照两份材料"}),
        )
    } else if w.duty == "builder" {
        (
            "forge_contribution",
            json!({"file":"result.txt","content":"正文","verification":"核对文本"}),
        )
    } else {
        ("forge_direction", direction())
    };
    assert!(agent::tool(w, "forge_first_check", &id(), &first()).is_err());
    assert!(audit(w, "clear").is_err());
    let before = context(w)?;
    assert!(before["entryCheck"]["facts"]["activeMs"].is_i64());
    assert_eq!(before["entryCheck"]["phase"], "initial");
    assert_eq!(before["entryCheck"]["role"], w.duty);
    assert!(before["brief"]["originalRequest"].is_string());
    assert!(before["criteria"].is_array());
    for k in [
        "supervision",
        "reviewFeedback",
        "verificationFeedback",
        "history",
        "controllerAnswer",
        "plan",
    ] {
        assert!(before.get(k).is_none());
    }
    assert!(!before.to_string().contains("旧方案标记"));
    assert_eq!(context(w)?, before);
    assert!(agent::tool(w, name, &id(), &args).is_err());
    let call = id();
    let r = agent::tool(w, "forge_first_check", &call, &first())?;
    assert_eq!(r["recorded"], true);
    assert_eq!(r, agent::tool(w, "forge_first_check", &call, &first())?);
    assert!(agent::tool(w, "forge_first_check", &id(), &first()).is_err());
    assert!(agent::tool(w, name, &id(), &args).is_err());
    assert_eq!(status(&w.mission)?["adaptive"]["stage"], "compare");
    assert!(audit(w, "clear").is_err());
    let after = context(w)?;
    assert_eq!(after["entryCheck"]["phase"], "compare");
    assert_eq!(
        after["entryCheck"]["initial"]["identity"]["thread"],
        w.thread
    );
    assert_eq!(
        after["entryCheck"]["initial"]["evidence"],
        first()["evidence"]
    );
    assert_eq!(status(&w.mission)?["adaptive"]["stage"], "audit");
    assert!(agent::tool(w, name, &id(), &args).is_err());
    assert_eq!(audit(w, outcome)?["mayJoin"], outcome == "clear");
    assert!(audit(w, "clear").is_err());
    if outcome == "clear" {
        assert_eq!(status(&w.mission)?["adaptive"]["stage"], "submit");
    } else {
        assert!(agent::tool(w, name, &id(), &args).is_err());
    }
    Ok(after)
}
fn take_over(w: Work) -> Result<()> {
    let mid = &w.mission;
    assert_eq!(status(mid)?["adaptive"]["controller"], "A");
    agent::tool(&w, "forge_direction", &id(), &direction())?;
    let waiting = status(mid)?;
    assert_eq!(waiting["adaptive"]["stage"], "finishing");
    assert_eq!(waiting["controller"]["id"], waiting["lead"]["id"]);
    complete(w.clone())?;
    let after = status(mid)?;
    assert_eq!(after["controller"]["id"], w.id);
    assert_eq!(after["adaptive"]["controller"], "D");
    Ok(())
}
fn running(ms: i64, start: u64, cap: u64, active: bool) -> Result<(String, Work)> {
    fixture(ms, start, cap, active, json!({}))
}
fn fixture(
    ms: i64,
    start: u64,
    cap: u64,
    active: bool,
    mut options: Value,
) -> Result<(String, Work)> {
    options["mode"] = json!("copy");
    options["structure"] = json!("adaptive");
    options["startRoles"] = json!(start);
    options["maxRoles"] = json!(cap);
    let mid = setup(options)?;
    if start == 3 {
        check(false)?;
    }
    let w = claim("lead")?;
    let c = store::db()?;
    let begin = now() - ms;
    c.execute(
        "UPDATE mission_log SET body=json_set(body,'$.at',?) WHERE mission=?",
        params![begin - 30, mid],
    )?;
    c.execute(
        "UPDATE events SET at=? WHERE work=? AND kind='instance.claimed'",
        params![begin - 3, w.id],
    )?;
    for (at, kind, data) in [
        (
            begin - 2,
            "turn.dispatch",
            json!({"instance":w.instance,"thread":w.thread,"rev":w.rev}),
        ),
        (
            begin - 1,
            "turn.accepted",
            json!({"thread":w.thread,"turn":w.turn}),
        ),
        (
            begin,
            "turn/started",
            json!({"instance":w.instance,"thread":w.thread,"turn":w.turn,"payload":{}}),
        ),
    ] {
        c.execute(
            "INSERT INTO events(work,rev,at,kind,body) VALUES(?,?,?,?,?)",
            params![w.id, w.rev, at, kind, data.to_string()],
        )?;
    }
    if active {
        action(&w)?;
    }
    Ok((mid, w))
}
fn action(w: &Work) -> Result<()> {
    store::record(
        &store::db()?,
        w,
        "item/completed",
        json!({"instance":w.instance,"thread":w.thread,"turn":w.turn,
        "payload":{"id":id(),"type":"fileChange","status":"completed"}}),
    )
}

#[test]
fn tiny_delivers_with_two_distinct_roles_and_no_monitor() -> Result<()> {
    let mid = setup(json!({"mode":"copy","structure":"adaptive"}))?;
    let v = status(&mid)?;
    assert_assignment(&v, &["lead", "review"]);
    assert_eq!(v["adaptive"]["nextMs"], 600000);
    assert_eq!(v["adaptive"]["startedRoles"], 0);
    assert!(v["inspector"].is_null());
    let lead = claim("lead")?;
    assert_eq!(context(&lead)?["staffing"]["controller"], "A");
    agent::tool(
        &lead,
        "forge_message",
        &id(),
        &json!({"text":"旧方案标记","needsAnswer":false}),
    )?;
    tick()?;
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    finish_lead(lead)?;
    let b = claim("review")?;
    let v = context(&b)?;
    assert!(v.get("supervision").is_none() && v.get("staffing").is_none());
    assert!(!v.to_string().contains("旧方案标记"));
    report(b, "pass", "通过", "result.txt")?;
    let v = status(&mid)?;
    assert_eq!(v["phase"], "delivered");
    assert_eq!(v["rolesCovered"], true);
    assert_eq!(v["adaptive"]["startedRoles"], 2);
    assert!(v["adaptive"]["nextMs"].is_null());
    Ok(())
}

#[test]
fn controls_are_explicit_and_caps_bind() -> Result<()> {
    for q in [
        json!({"startRoles":2}),
        json!({"structure":"small","maxRoles":4}),
        json!({"structure":"adaptive","startRoles":"3"}),
        json!({"structure":"adaptive","maxRoles":5}),
        json!({"structure":"adaptive","startRoles":3,"maxRoles":2}),
        json!({"structure":"adaptive","allowConsult":true,"startRoles":4}),
        json!({"structure":"adaptive","review":false}),
    ] {
        assert!(setup(q).is_err());
    }
    for (start, cap) in [(2, 2), (2, 3), (2, 4), (3, 3), (3, 4), (4, 4)] {
        let mid =
            setup(json!({"structure":"adaptive","startRoles":start,"maxRoles":cap,"held":true}))?;
        let v = status(&mid)?;
        assert_eq!(v["adaptive"]["roles"], start);
        assert_eq!(v["adaptive"]["maxRoles"], cap);
        assert_eq!(v["adaptive"]["nextMs"].is_null(), start == cap);
        assert_eq!(v["participants"].as_array().unwrap().len(), start);
        assert_eq!(v["rolesAssigned"], true);
        assert_eq!(v["adaptive"]["startedRoles"], 0);
    }
    let (mid, _) = running(1_600_000, 2, 2, true)?;
    tick()?;
    assert_eq!(status(&mid)?["adaptive"]["roles"], 2);
    Ok(())
}

#[test]
fn time_needs_fresh_evidence_not_progress_alone_or_a_finished_turn() -> Result<()> {
    let (mid, _) = running(580_000, 2, 4, true)?;
    tick()?;
    assert_eq!(status(&mid)?["adaptive"]["roles"], 2);
    let (mid, w) = running(605_000, 2, 4, false)?;
    agent::tool(
        &w,
        "forge_message",
        &id(),
        &json!({"text":"旧方案标记","needsAnswer":false}),
    )?;
    tick()?;
    let a = &status(&mid)?["adaptive"];
    assert_eq!(a["roles"], 2);
    assert!(text(a, "next").contains("等待新的施工动作"));
    decide(&mid, "pause", json!({}))?;
    tick()?;
    assert_eq!(status(&mid)?["adaptive"]["roles"], 2);
    decide(&mid, "resume", json!({}))?;
    action(&w)?;
    tick()?;
    tick()?;
    let s = status(&mid)?;
    assert_eq!(s["adaptive"]["roles"], 3);
    assert!(s["adaptive"]["nextMs"].is_null());
    assert_eq!(s["adaptive"]["formalRoles"], 2);
    assert_eq!(s["participants"].as_array().unwrap().len(), 3);
    let inspector = claim("inspector")?;
    let ctx = join(&inspector)?;
    assert_eq!(ctx["supervision"]["observations"]["progress"], "旧方案标记");
    receipt(&inspector, false)?;
    complete(inspector)?;
    assert_eq!(status(&mid)?["adaptive"]["stage"], "watching");
    let (mid, w) = running(610_000, 2, 4, true)?;
    finish_lead(w)?;
    assert_eq!(status(&mid)?["phase"], "reviewing");
    assert_eq!(status(&mid)?["adaptive"]["roles"], 2);
    Ok(())
}

#[test]
fn overdue_steps_one_at_a_time_and_preserves_the_builder() -> Result<()> {
    let (mid, w) = running(4_100_000, 2, 4, true)?;
    tick()?;
    let c = claim("inspector")?;
    assert_eq!(status(&mid)?["adaptive"]["roles"], 3);
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    join(&c)?;
    receipt(&c, false)?;
    complete(c)?;
    action(&w)?;
    tick()?;
    let now_three = status(&mid)?;
    assert_eq!(now_three["adaptive"]["formalRoles"], 3);
    assert!(now_three["adaptive"]["nextMs"].as_i64().unwrap() >= 6_800_000);
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    let (mid, w) = running(2_710_000, 3, 4, true)?;
    tick()?;
    let d = claim("controller")?;
    assert_eq!(status(&mid)?["adaptive"]["stage"], "initial");
    let ctx = join(&d)?;
    assert_eq!(ctx["supervision"]["finding"]["status"], "clear");
    take_over(d)?;
    let after = context(&w)?;
    assert_eq!(after["staffing"]["controller"], "D");
    assert_eq!(
        after["supervision"]["decision"]["plan"],
        direction()["plan"]
    );
    assert_eq!(store::load(&store::db()?, &w.id)?.thread, w.thread);
    assert_eq!(status(&mid)?["participants"].as_array().unwrap().len(), 4);
    assert_eq!(status(&mid)?["lead"]["path"], w.path);
    Ok(())
}

#[test]
fn retry_needs_a_new_dialogue_with_a_fresh_first_read() -> Result<()> {
    let (mid, _) = running(620_000, 2, 4, true)?;
    tick()?;
    let old = claim("inspector")?;
    context(&old)?;
    agent::tool(&old, "forge_first_check", &id(), &first())?;
    complete(old.clone())?;
    let state = status(&mid)?;
    assert_eq!(state["phase"], "blocked");
    assert_eq!(state["adaptive"]["stage"], "blocked");
    decide(&mid, "retry-supervision", json!({"confirm":true}))?;
    let new = claim("inspector")?;
    assert_ne!(old.id, new.id);
    assert_ne!(old.thread, new.thread);
    assert!(context(&old).is_err());
    join(&new)?;
    receipt(&new, false)?;
    complete(new)?;
    let state = status(&mid)?;
    assert_eq!(state["adaptive"]["roles"], 3);
    assert_eq!(state["adaptive"]["startedRoles"], 2);
    assert_eq!(state["participants"].as_array().unwrap().len(), 4);
    Ok(())
}

#[test]
fn two_adjacent_failures_trigger_blind_checks_before_repair_and_preserve_approval() -> Result<()> {
    let mid = setup(json!({"structure":"adaptive","mode":"copy","owner":"external","maxFixes":3}))?;
    let a = claim("lead")?;
    finish_lead(a.clone())?;
    report(
        claim("review")?,
        "fail",
        "旧方案标记：第一版复现",
        "第一入口失败",
    )?;
    let c = claim("inspector")?;
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    let ctx = join(&c)?;
    assert!(ctx["reviewFeedback"].to_string().contains("旧方案标记"));
    receipt(&c, false)?;
    complete(c)?;
    let a2 = claim("lead")?;
    assert_eq!(a2.thread, a.thread);
    finish_lead(a2)?;
    report(
        claim("review")?,
        "fail",
        "旧方案标记：第二版复现",
        "另一入口失败",
    )?;
    let d = claim("controller")?;
    let ctx = join(&d)?;
    assert_eq!(ctx["entryCheck"]["previous"]["finding"]["status"], "clear");
    assert_eq!(ctx["supervision"]["repairPending"], true);
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    take_over(d)?;
    check(false)?;
    let a3 = claim("lead")?;
    assert_eq!((&a3.id, &a3.thread, &a3.path), (&a.id, &a.thread, &a.path));
    assert_eq!(context(&a3)?["staffing"]["controller"], "D");
    finish_lead(a3)?;
    report(claim("review")?, "pass", "核对通过", "两个入口")?;
    let v = status(&mid)?;
    assert_eq!(v["phase"], "ready");
    assert_eq!(v["rolesCovered"], true);
    assert_eq!(v["adaptive"]["startedRoles"], 4);
    assert_eq!(v["fixes"], 2);
    assert_eq!(v["participants"].as_array().unwrap().len(), 6);
    decide(
        &mid,
        "approve",
        json!({"confirm":true,"seq":v["candidate"]["seq"],"checks":v["checks"]}),
    )?;
    assert_eq!(status(&mid)?["phase"], "delivered");
    Ok(())
}

fn reject_one(mut b: Work, index: usize) -> Result<()> {
    let ctx = context(&b)?;
    let checks:Vec<_>=ctx["criteria"].as_array().unwrap().iter().enumerate().map(|(i,criterion)|
        json!({"criterion":criterion,"status":if i==index{"fail"}else{"pass"},"actual":format!("检查第 {i} 项"),"evidence":format!("result.txt {index}")})
    ).collect();
    agent::tool(&b, "forge_verdict", &id(), &json!({"checks":checks}))?;
    b.status = "done".into();
    store::save(&store::db()?, &mut b)?;
    tick()
}

#[test]
fn unrelated_or_untested_findings_do_not_supply_a_repeat() -> Result<()> {
    let mid = setup(json!({"mode":"copy","structure":"adaptive","maxFixes":4}))?;
    round("untested", "暂时无法核实")?;
    assert_eq!(status(&mid)?["adaptive"]["roles"], 2);
    finish_lead(claim("lead")?)?;
    reject_one(claim("review")?, 0)?;
    let c = claim("inspector")?;
    join(&c)?;
    receipt(&c, false)?;
    complete(c)?;
    finish_lead(claim("lead")?)?;
    reject_one(claim("review")?, 1)?;
    assert_eq!(status(&mid)?["adaptive"]["roles"], 3);
    check(false)?;
    Ok(())
}

#[test]
fn no_early_fourth_seat_and_full_start_keeps_predispatch_review() -> Result<()> {
    let (mid, _) = running(2_680_000, 3, 4, true)?;
    tick()?;
    assert_eq!(status(&mid)?["adaptive"]["roles"], 3);
    let mid = setup(json!({"structure":"adaptive","mode":"copy","startRoles":4}))?;
    let d = plan("planning", "查第二入口")?;
    check(true)?;
    assert_eq!(plan("dispatching", "对照两个入口")?, d);
    let a = claim("lead")?;
    assert!(a.prompt.contains("对照两个入口"));
    assert_eq!(context(&a)?["staffing"]["controller"], "D");
    finish_lead(a)?;
    report(claim("review")?, "pass", "实测", "两入口")?;
    assert_eq!(status(&mid)?["phase"], "delivered");
    Ok(())
}

#[test]
fn claimed_seat_cannot_cross_pause_or_revocation_before_dispatch_or_read() -> Result<()> {
    for event in ["pause", "revoke"] {
        let (mid, _) = running(620_000, 2, 4, true)?;
        tick()?;
        let c = engine::next_on(&mut store::db()?)?.context("缺监察")?;
        assert_eq!(c.duty, "inspector");
        decide(&mid, event, json!({}))?;
        let tid = id();
        assert!(driver::register_dispatch(&c, &tid, json!({"thread":tid})).is_err());
        decide(&mid, "resume", json!({}))?;
        assert!(driver::register_dispatch(&c, &tid, json!({"thread":tid})).is_err());
        assert!(!store::load(&store::db()?, &c.id)?.sent);
        let (mid, _) = running(620_000, 2, 4, true)?;
        tick()?;
        let c = claim("inspector")?;
        decide(&mid, event, json!({}))?;
        decide(&mid, "resume", json!({}))?;
        assert!(context(&c).is_err());
        complete(c)?;
        assert_eq!(status(&mid)?["adaptive"]["stage"], "blocked");
    }
    Ok(())
}

#[test]
fn stale_controller_decision_must_be_compared_again_before_takeover() -> Result<()> {
    let (mid, a) = running(2_710_000, 3, 4, true)?;
    tick()?;
    let d = claim("controller")?;
    join(&d)?;
    agent::tool(&d, "forge_direction", &id(), &direction())?;
    agent::tool(
        &a,
        "forge_message",
        &id(),
        &json!({"text":"新的双入口方案","needsAnswer":false}),
    )?;
    complete(d.clone())?;
    let state = status(&mid)?;
    assert_eq!(state["adaptive"]["stage"], "compare");
    assert_eq!(state["controller"]["id"], a.id);
    assert!(state["supervision"]["decision"].is_null());
    let again = claim("controller")?;
    assert_eq!(again.thread, d.thread);
    assert_eq!(again.rev, 2);
    assert!(agent::tool(&again, "forge_direction", &id(), &direction()).is_err());
    let ctx = context(&again)?;
    assert_eq!(
        ctx["supervision"]["observations"]["progress"],
        "新的双入口方案"
    );
    assert_eq!(ctx["entryCheck"]["phase"], "compare");
    assert!(agent::tool(&again, "forge_direction", &id(), &direction()).is_err());
    audit(&again, "clear")?;
    take_over(again)?;
    let state = status(&mid)?;
    assert_eq!(state["adaptive"]["handoff"]["transport"], "pending");
    assert!(state["adaptive"]["handoff"]["readAt"].is_null());
    context(&a)?;
    let state = status(&mid)?;
    assert!(state["adaptive"]["handoff"]["readAt"].is_i64());
    for event in ["adaptive.initial", "adaptive.joined"] {
        assert_eq!(
            state["history"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|v| v["event"] == event)
                .count(),
            1
        );
    }
    Ok(())
}

#[test]
fn failed_handoff_blocks_rework_and_late_notice_does_not_imply_read() -> Result<()> {
    let (mid, mut a) = running(2_710_000, 3, 4, true)?;
    tick()?;
    let d = claim("controller")?;
    context(&d)?;
    fs::write(PathBuf::from(&a.path).join("result.txt"), "done")?;
    a.digest = text(&workspace::measure(&a)?, "digest").into();
    complete(a.clone())?;
    complete(d)?;
    let v = status(&mid)?;
    assert_eq!(v["phase"], "blocked");
    assert_eq!(v["reworkBlocker"]["status"], "supervision.blocked");
    assert!(decide(&mid, "rework", json!({"text":"绕过检查","confirm":true})).is_err());
    assert_eq!(status(&mid)?["fixes"], 0);
    assert_eq!(store::load(&store::db()?, &a.id)?.rev, 1);
    decide(&mid, "retry-supervision", json!({"confirm":true}))?;
    let new = claim("controller")?;
    join(&new)?;
    take_over(new)?;
    let v = status(&mid)?;
    assert_eq!(v["adaptive"]["handoff"]["status"], "late");
    assert!(v["adaptive"]["handoff"]["readAt"].is_null());
    Ok(())
}

#[test]
fn new_controller_replacing_a_seated_one_restarts_independent_check() -> Result<()> {
    let (mid, a) = running(2_710_000, 3, 4, true)?;
    tick()?;
    let d = claim("controller")?;
    join(&d)?;
    take_over(d.clone())?;
    agent::tool(
        &a,
        "forge_message",
        &id(),
        &json!({"text":"更新施工计划","needsAnswer":false}),
    )?;
    tick()?;
    check(true)?;
    let prior = claim("controller")?;
    assert_eq!(prior.id, d.id);
    assert!(context(&prior)?.get("entryCheck").is_none());
    complete(prior)?;
    decide(&mid, "retry-supervision", json!({"confirm":true}))?;
    let replacement = claim("controller")?;
    assert_ne!(replacement.thread, d.thread);
    let after = join(&replacement)?;
    assert_eq!(after["supervision"]["finding"]["status"], "risk");
    take_over(replacement)?;
    assert_eq!(status(&mid)?["adaptive"]["roles"], 4);
    Ok(())
}

#[test]
fn manual_join_and_correction_never_install_a_member_on_a_negative_audit() -> Result<()> {
    for outcome in ["detour", "dead_end", "insufficient"] {
        let (mid, a) = running(10_000, 3, 4, false)?;
        let before = status(&mid)?;
        assert_eq!(before["adaptive"]["canAdd"], true);
        assert!(decide(&mid, "add-member", json!({"role":"builder","confirm":true})).is_err());
        let q = json!({"cmd":"mission","action":"add-member","id":mid,"epoch":before["epoch"],"op":id(),"confirm":true,"role":"controller"});
        let invited = execute(&q)?;
        assert_eq!(invited, execute(&q)?);
        assert_eq!(invited["adaptive"]["formalRoles"], 3);
        assert!(
            decide(
                &mid,
                "add-member",
                json!({"role":"controller","confirm":true})
            )
            .is_err()
        );
        let d = claim("controller")?;
        assert!(d.profile.contains("独立审计") && !d.profile.contains("你是 Forge 常设主控"));
        assess(&d, outcome)?;
        complete(d.clone())?;
        let state = status(&mid)?;
        assert_eq!(state["adaptive"]["stage"], "correction");
        assert_eq!(state["adaptive"]["audit"]["outcome"], outcome);
        assert_eq!(state["adaptive"]["formalRoles"], 3);
        assert_eq!(state["controller"]["id"], a.id);
        assert_eq!(state["fixes"], 0);
        assert!(state["supervision"]["decision"].is_null());
        assert!(decide(&mid, "rework", json!({"confirm":true,"text":"跳过检查"})).is_err());
        decide(
            &mid,
            "retry-supervision",
            json!({"confirm":true,"text":"旧方案标记，已补第二个入口的验证"}),
        )?;
        let next = claim("controller")?;
        assert_ne!(next.thread, d.thread);
        let ctx = join(&next)?;
        assert_eq!(
            ctx["entryCheck"]["remedy"]["priorAudit"]["outcome"],
            outcome
        );
        assert!(text(&ctx["entryCheck"]["remedy"], "correction").contains("旧方案标记"));
        take_over(next)?;
        assert_eq!(status(&mid)?["adaptive"]["formalRoles"], 4);
    }
    Ok(())
}

#[test]
fn optional_hour_threshold_contributor_is_scoped_and_keeps_a_in_charge() -> Result<()> {
    let q = json!({"threeMinutes":60,"fourthRole":"builder"});
    let (mid, _) = fixture(3_580_000, 3, 4, true, q.clone())?;
    tick()?;
    assert_eq!(status(&mid)?["adaptive"]["roles"], 3);
    let (mid, a) = fixture(3_610_000, 3, 4, true, q)?;
    tick()?;
    let d = claim("builder")?;
    join(&d)?;
    let submit = |path: &str| {
        agent::tool(
            &d,
            "forge_contribution",
            &id(),
            &json!({"file":path,"content":"abc\n","verification":"核实换行"}),
        )
    };
    assert!(submit("../other.txt").is_err());
    assert!(submit("original.txt").is_err());
    assert!(agent::tool(&d, "forge_direction", &id(), &direction()).is_err());
    submit("result.txt")?;
    assert!(context(&a)?.get("contribution").is_none());
    complete(d.clone())?;
    let state = status(&mid)?;
    assert_eq!(state["adaptive"]["formalRoles"], 4);
    assert_eq!(state["controller"]["id"], a.id);
    assert_eq!(state["builder"]["id"], d.id);
    let ctx = context(&a)?;
    assert_eq!(ctx["contribution"]["content"], "abc\n");
    assert!(!PathBuf::from(&a.path).join("result.txt").exists());
    assert_eq!(ctx["staffing"]["controller"], "A");
    Ok(())
}

#[test]
fn insertion_needs_an_active_team_and_a_valid_vacancy() -> Result<()> {
    for opt in [
        json!({"structure":"adaptive","threeMinutes":20}),
        json!({"structure":"adaptive","fourthRole":"lead"}),
        json!({"structure":"adaptive","maxRoles":3,"fourthRole":"builder"}),
        json!({"structure":"small","threeMinutes":45}),
        json!({"structure":"adaptive","startRoles":4,"threeMinutes":60}),
    ] {
        assert!(setup(opt).is_err());
    }
    let (mid, _) = running(1_000, 2, 3, true)?;
    decide(&mid, "pause", json!({}))?;
    let request = json!({"role":"inspector","confirm":true});
    assert!(decide(&mid, "add-member", request.clone()).is_err());
    decide(&mid, "resume", json!({}))?;
    decide(&mid, "add-member", request.clone())?;
    let c = claim("inspector")?;
    join(&c)?;
    receipt(&c, false)?;
    complete(c)?;
    assert!(decide(&mid, "add-member", request).is_err());
    assert_eq!(status(&mid)?["adaptive"]["formalRoles"], 3);
    Ok(())
}
