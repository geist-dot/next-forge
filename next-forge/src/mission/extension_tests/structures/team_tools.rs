//! Drive the team path through real claims, dynamic tools and decisions.
//! An audit never doubles as an appointment or a sealed review.
use super::*;
mod continuity;

fn context(w: &Work) -> Result<Value> {
    agent::tool(w, "forge_mission_context", &id(), &json!({}))
}

fn change(mid: &str, decision: &str, mut args: Value) -> Result<Value> {
    args["teamVersion"] = status(mid)?["team"]["version"].clone();
    args["reason"] = json!("核对两个入口和未完成的工作");
    args["decision"] = json!(decision);
    decide(mid, "team-change", args)
}

fn start() -> Result<(String, Work)> {
    let mid = setup(
        json!({"mode":"copy","structure":"team","originalRequest":"核对结果并保留原件",
        "userReason":"从两个实际入口回查"}),
    )?;
    let lead = claim("lead")?;
    let v = context(&lead)?;
    assert_eq!(v["team"]["formalRoles"], 1);
    assert_eq!(v["team"]["controller"], "A");
    agent::tool(
        &lead,
        "forge_message",
        &id(),
        &json!({"needsAnswer":false,"text":"旧路线标记，曾考虑只查第一入口"}),
    )?;
    Ok((mid, lead))
}

fn first() -> Value {
    json!({"status":"risk","evidence":"未见两个入口的原件比对证据","check":"核实正常和异常路径"})
}

fn audit(outcome: &str) -> Value {
    json!({"outcome":outcome,"need":"build","evidence":"按原条件分别打开第二个入口及正常入口","action":"保留两个入口的核查记录"})
}

fn contribution(path: &str) -> Value {
    json!({"file":path,"content":"有效施工成果","verification":"打开核对内容并复查原件"})
}

fn checkpoint(lead: &Work) -> Result<()> {
    let mut current = lead.clone();
    current.digest = text(&workspace::measure(&current)?, "digest").to_owned();
    complete(current)
}

fn invite(mid: &str, lead: &Work, outcome: &str) -> Result<Work> {
    change(mid, "invite", json!({}))?;
    let s = status(mid)?;
    assert_eq!(s["team"]["stage"], "audit");
    assert_eq!(s["team"]["roles"], 2);
    assert_eq!(s["team"]["formalRoles"], 1);
    let w = claim("builder")?;
    assert!(!w.writable());
    assert!(!w.prompt.contains("旧路线标记"));
    assert!(!w.profile.contains("旧路线标记"));
    let call = id();
    assert!(agent::tool(&w, "forge_first_check", &call, &first()).is_err());
    let blind = context(&w)?;
    assert_eq!(blind["entryCheck"]["phase"], "initial");
    assert!(blind["entryCheck"].get("role").is_none());
    assert!(blind["entryCheck"]["facts"]["activeMs"].is_i64());
    assert_eq!(blind["brief"]["originalRequest"], "核对结果并保留原件");
    assert_eq!(blind["brief"]["userReason"], "从两个实际入口回查");
    assert_eq!(blind["criteria"].as_array().unwrap().len(), 2);
    assert!(!blind.to_string().contains("旧路线标记"));
    for key in [
        "team",
        "assignments",
        "assignment",
        "teamReceipts",
        "observations",
        "reviewFeedback",
        "history",
        "proposal",
        "audit",
    ] {
        assert!(blind.get(key).is_none(), "初判提前获得 {key}");
    }
    assert_eq!(blind, context(&w)?);
    assert!(agent::tool(&w, "forge_contribution", &id(), &contribution("result.txt")).is_err());
    let r = agent::tool(&w, "forge_first_check", &call, &first())?;
    assert_eq!(r, agent::tool(&w, "forge_first_check", &call, &first())?);
    assert!(agent::tool(&w, "forge_first_check", &call, &json!({})).is_err());
    assert!(agent::tool(&w, "forge_first_check", &id(), &first()).is_err());
    assert!(agent::tool(&w, "forge_route_audit", &id(), &audit(outcome)).is_err());
    let after = context(&w)?;
    assert_eq!(after["entryCheck"]["phase"], "compare");
    assert_eq!(
        after["entryCheck"]["initial"]["identity"]["thread"],
        w.thread
    );
    assert!(after["history"].to_string().contains("旧路线标记"));
    let call = id();
    let r = agent::tool(&w, "forge_route_audit", &call, &audit(outcome))?;
    assert_eq!(r["recorded"], true);
    assert_eq!(
        r,
        agent::tool(&w, "forge_route_audit", &call, &audit(outcome))?
    );
    assert!(agent::tool(&w, "forge_route_audit", &id(), &audit(outcome)).is_err());
    assert!(agent::tool(&w, "forge_contribution", &id(), &contribution("result.txt")).is_err());
    assert!(change(mid, "assign", json!({"roles":"lead,builder"})).is_err());
    complete(w.clone())?;
    assert!(context(&w).is_err());
    assert_eq!(status(mid)?["team"]["stage"], "audit");
    assert!(change(mid, "hold", json!({})).is_err());
    assert!(change(mid, "correct", json!({})).is_err());
    checkpoint(lead)?;
    let state = status(mid)?;
    assert_eq!(state["team"]["audit"]["outcome"], outcome);
    assert_eq!(
        state["team"]["stage"],
        if outcome == "clear" {
            "decision"
        } else {
            "correction"
        }
    );
    assert_eq!(state["team"]["formalRoles"], 1);
    Ok(w)
}

#[test]
fn blind_entry_is_frozen_then_another_turn_delivers_the_scoped_file() -> Result<()> {
    let (mid, lead) = start()?;
    let old = status(&mid)?["team"]["version"].clone();
    let auditor = invite(&mid, &lead, "clear")?;
    assert!(
        decide(
            &mid,
            "team-change",
            json!({"teamVersion":old,"decision":"assign",
        "roles":"lead,builder","reason":"旧决定"})
        )
        .is_err()
    );
    change(&mid, "assign", json!({"roles":"lead,builder"}))?;
    let b = claim("builder")?;
    assert_eq!(b.id, auditor.id);
    assert_eq!(b.thread, auditor.thread);
    assert_ne!(b.instance, auditor.instance);
    assert!(context(&auditor).is_err());
    assert!(agent::tool(&b, "forge_contribution", &id(), &contribution("result.txt")).is_err());
    let ctx = context(&b)?;
    assert_eq!(ctx["assignment"]["role"], "builder");
    assert_eq!(ctx["assignments"][0]["role"], "lead");
    assert!(ctx.get("entryCheck").is_none());
    for path in ["original.txt", "../result.txt", "a/../result.txt"] {
        assert!(agent::tool(&b, "forge_contribution", &id(), &contribution(path)).is_err());
    }
    assert!(agent::tool(&b, "forge_route_audit", &id(), &audit("clear")).is_err());
    agent::tool(&b, "forge_contribution", &id(), &contribution("result.txt"))?;
    assert_eq!(status(&mid)?["team"]["formalRoles"], 1);
    complete(b.clone())?;
    tick()?;
    let lead = claim("lead")?;
    if context(&lead)?["team"]["mustAccept"] == true {
        agent::tool(
            &lead,
            "forge_team_accept",
            &id(),
            &json!({"reason":"已核对分工与现有回执","nextAction":"原副本验证并集成正文"}),
        )?;
    }
    let after = context(&lead)?;
    assert_eq!(after["team"]["formalRoles"], 2);
    assert_eq!(after["contributions"][0]["work"], b.id);
    assert_eq!(after["contributions"][0]["content"], "有效施工成果");
    assert_eq!(after["team"]["controller"], "A");
    Ok(())
}

#[test]
fn retry_preserves_the_first_check_but_requires_another_comparison_in_the_same_thread() -> Result<()>
{
    let (mid, lead) = start()?;
    change(&mid, "invite", json!({}))?;
    let original = claim("builder")?;
    context(&original)?;
    agent::tool(&original, "forge_first_check", &id(), &first())?;
    let prior = context(&original)?["entryCheck"]["initial"].clone();
    // Terminate the simulated turn without the required final route audit.
    complete(original.clone())?;
    checkpoint(&lead)?;
    assert_eq!(status(&mid)?["team"]["stage"], "blocked");
    assert!(change(&mid, "assign", json!({"roles":"lead,builder"})).is_err());
    change(&mid, "retry", json!({}))?;
    let resumed = claim("builder")?;
    assert_eq!(resumed.thread, original.thread);
    assert_ne!(resumed.turn, original.turn);
    assert!(agent::tool(&resumed, "forge_route_audit", &id(), &audit("clear")).is_err());
    let view = context(&resumed)?;
    assert_eq!(view["entryCheck"]["initial"], prior);
    assert_eq!(view["entryCheck"]["phase"], "compare");
    assert!(agent::tool(&resumed, "forge_first_check", &id(), &first()).is_err());
    agent::tool(&resumed, "forge_route_audit", &id(), &audit("clear"))?;
    complete(resumed.clone())?;
    let s = status(&mid)?;
    assert_eq!(s["team"]["stage"], "decision");
    assert_eq!(s["team"]["audit"]["turn"], resumed.turn);
    assert_eq!(s["team"]["audit"]["leadRev"], prior["leadRev"]);
    Ok(())
}

#[test]
fn request_is_evidence_only_and_cannot_preassign_or_duplicate_a_seat() -> Result<()> {
    let (mid, lead) = start()?;
    let args = json!({"reason":"两份计划出现冲突","evidence":"计划分别要求保留和覆盖同一份记录"});
    let mut invalid = args.clone();
    invalid["role"] = json!("controller");
    assert!(agent::tool(&lead, "forge_team_request", &id(), &invalid).is_err());
    assert!(
        agent::tool(
            &lead,
            "forge_team_accept",
            &id(),
            &json!({"reason":"直接接权","nextAction":"覆盖"})
        )
        .is_err()
    );
    let call = id();
    let first = agent::tool(&lead, "forge_team_request", &call, &args)?;
    assert_eq!(
        first,
        agent::tool(&lead, "forge_team_request", &call, &args)?
    );
    assert_eq!(first["hired"], false);
    let duplicate = agent::tool(&lead, "forge_team_request", &id(), &args)?;
    assert_eq!(duplicate["id"], first["id"]);
    assert_eq!(duplicate["duplicate"], true);
    let state = status(&mid)?;
    assert_eq!(state["team"]["formalRoles"], 1);
    assert_eq!(state["team"]["started"], 1);
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    change(&mid, "invite", json!({}))?;
    let auditor = claim("builder")?;
    let first = context(&auditor)?;
    assert!(!first.to_string().contains("两份计划出现冲突"));
    assert!(agent::tool(&auditor, "forge_team_request", &id(), &args).is_err());
    Ok(())
}

#[test]
fn every_uncleared_audit_needs_evidence_and_the_original_auditor() -> Result<()> {
    for outcome in ["local", "route", "power", "insufficient"] {
        let (mid, lead) = start()?;
        let original = invite(&mid, &lead, outcome)?;
        assert!(
            change(
                &mid,
                "assign",
                json!({"roles":"lead,builder","authority":true})
            )
            .is_err()
        );
        assert!(change(&mid, "resolve", json!({"authority":true})).is_err());
        let revise = "原责任人复现并改正，第二入口和相邻正常入口均保留原件，按已核准指令复查。";
        if outcome == "power" {
            assert!(change(&mid, "resolve", json!({"revise":revise})).is_err());
        }
        change(
            &mid,
            "resolve",
            json!({"revise":revise,"authority":outcome=="power"}),
        )?;
        let again = claim("builder")?;
        assert_eq!(again.id, original.id);
        assert_eq!(again.thread, original.thread);
        assert_eq!(again.rev, original.rev + 1);
        assert!(agent::tool(&again, "forge_route_audit", &id(), &audit("clear")).is_err());
        let proof = context(&again)?;
        assert_eq!(proof["entryCheck"]["phase"], "compare");
        assert_eq!(proof["entryCheck"]["initial"]["turn"], original.turn);
        assert_eq!(proof["entryCheck"]["correction"], revise);
        assert!(agent::tool(&again, "forge_first_check", &id(), &first()).is_err());
        agent::tool(&again, "forge_route_audit", &id(), &audit("clear"))?;
        complete(again)?;
        assert_eq!(status(&mid)?["team"]["stage"], "decision");
        if outcome == "power" {
            assert!(change(&mid, "assign", json!({"roles":"lead,builder"})).is_err());
        }
        change(
            &mid,
            "assign",
            json!({"roles":"solo,retired","authority":outcome=="power"}),
        )?;
        let team = status(&mid)?["team"].clone();
        assert_eq!(team["formalRoles"], 1);
        assert_eq!(team["started"], 2);
        assert_eq!(team["members"][1]["role"], "retired");
    }
    Ok(())
}

#[test]
fn controller_transfer_needs_authority_a_new_claim_and_a_completed_direction() -> Result<()> {
    let (mid, lead) = start()?;
    let auditor = invite(&mid, &lead, "clear")?;
    assert!(change(&mid, "assign", json!({"roles":"builder,controller"})).is_err());
    change(
        &mid,
        "assign",
        json!({"roles":"builder,controller","authority":true}),
    )?;
    let b = claim("builder")?;
    assert_eq!(b.thread, auditor.thread);
    assert_eq!(context(&b)?["assignment"]["role"], "controller");
    let plan = json!({"plan":"保留原件","verification":"两处都核对","reason":"遵循原约定"});
    for field in 0..3 {
        let mut stale = b.clone();
        match field {
            0 => stale.instance = id(),
            1 => stale.thread = id(),
            _ => stale.turn = id(),
        }
        assert!(agent::tool(&stale, "forge_direction", &id(), &plan).is_err());
    }
    assert!(agent::tool(&b, "forge_contribution", &id(), &contribution("result.txt")).is_err());
    agent::tool(&b, "forge_direction", &id(), &plan)?;
    assert_eq!(status(&mid)?["team"]["controller"], "A");
    complete(b.clone())?;
    tick()?;
    let lead = claim("lead")?;
    let latest = context(&lead)?;
    assert_eq!(latest["team"]["controller"], "B");
    assert_eq!(latest["teamReceipts"][0]["plan"], plan["plan"]);
    assert!(agent::tool(&b, "forge_direction", &id(), &plan).is_err());
    assert!(change(&mid, "reassign", json!({"roles":"lead,builder"})).is_err());
    change(
        &mid,
        "reassign",
        json!({"roles":"solo,retired","authority":true}),
    )?;
    let ack = json!({"reason":"施工与核查已收口","nextAction":"核对未决事项并继续集成"});
    assert!(agent::tool(&lead, "forge_team_accept", &id(), &ack).is_err());
    let proposed = context(&lead)?;
    assert_eq!(proposed["team"]["controller"], "B");
    assert_eq!(proposed["team"]["mustAccept"], true);
    agent::tool(&lead, "forge_team_accept", &id(), &ack)?;
    let back = context(&lead)?;
    assert_eq!(back["team"]["controller"], "A");
    assert_eq!(back["team"]["formalRoles"], 1);
    assert_eq!(back["team"]["members"][1]["role"], "retired");
    assert!(back["teamReceipts"].as_array().unwrap().is_empty());
    assert!(agent::tool(&b, "forge_direction", &id(), &plan).is_err());
    Ok(())
}

#[test]
fn correcting_the_copy_rechecks_the_same_first_assessment_against_the_new_revision() -> Result<()> {
    let (mid, lead) = start()?;
    fs::write(
        PathBuf::from(&lead.path).join("result.txt"),
        "只考虑首个入口",
    )?;
    let auditor = invite(&mid, &lead, "route")?;
    change(&mid, "correct", json!({}))?;
    let mut correction = claim("lead")?;
    assert_eq!(correction.thread, lead.thread);
    assert_eq!(correction.rev, lead.rev + 1);
    assert_eq!(context(&correction)?["team"]["stage"], "correcting");
    fs::write(
        PathBuf::from(&correction.path).join("result.txt"),
        "两个入口都保留原件",
    )?;
    correction.digest = text(&workspace::measure(&correction)?, "digest").to_owned();
    correction.reply = "两处入口与相邻样本均已复测".to_owned();
    complete(correction.clone())?;
    let check = claim("builder")?;
    assert_eq!(check.thread, auditor.thread);
    assert!(agent::tool(&check, "forge_route_audit", &id(), &audit("clear")).is_err());
    let revised = context(&check)?;
    assert_eq!(revised["entryCheck"]["phase"], "compare");
    assert_eq!(revised["entryCheck"]["initial"]["leadRev"], lead.rev);
    assert_eq!(revised["leadRev"], correction.rev);
    assert!(text(&revised["entryCheck"], "correction").contains(&correction.digest));
    agent::tool(&check, "forge_route_audit", &id(), &audit("clear"))?;
    complete(check)?;
    let state = status(&mid)?;
    assert_eq!(state["team"]["audit"]["leadRev"], correction.rev);
    assert_eq!(state["team"]["stage"], "decision");
    assert_eq!(state["fixes"], 1);
    Ok(())
}

#[test]
fn simultaneous_builders_share_the_roster_but_cannot_claim_one_anothers_file() -> Result<()> {
    setup_with_options(json!({"mode":"copy","structure":"team","startRoles":3,
        "changeScope":{"files":["result.txt","other.txt"]}}))?;
    let b = claim("builder")?;
    let c = claim("builder")?;
    let lead = claim("lead")?;
    let first = context(&b)?;
    let second = context(&c)?;
    assert_eq!(first["assignments"], second["assignments"]);
    assert_ne!(first["assignment"]["seat"], second["assignment"]["seat"]);
    assert!(first.get("entryCheck").is_none());
    agent::tool(&b, "forge_contribution", &id(), &contribution("result.txt"))?;
    assert!(agent::tool(&c, "forge_contribution", &id(), &contribution("result.txt")).is_err());
    let refreshed = context(&c)?;
    assert!(
        refreshed["assignments"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["work"] == b.id && r["reservedFile"] == "result.txt")
    );
    agent::tool(&c, "forge_contribution", &id(), &contribution("other.txt"))?;
    complete(b)?;
    assert!(
        context(&lead)?["contributions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    complete(c)?;
    assert_eq!(
        context(&lead)?["contributions"].as_array().unwrap().len(),
        2
    );
    Ok(())
}

#[test]
fn three_at_the_same_deadline_can_grow_to_four_or_merge_to_two() -> Result<()> {
    for overlap in [false, true] {
        let mid = setup_with_options(json!({"mode":"copy","structure":"team","startRoles":3,
            "changeScope":{"files":["one.txt","two.txt","three.txt"]}}))?;
        let b = claim("builder")?;
        let c = claim("builder")?;
        let _a = claim("lead")?;
        for (member, path) in [(b, "one.txt"), (c, "two.txt")] {
            context(&member)?;
            agent::tool(&member, "forge_contribution", &id(), &contribution(path))?;
            complete(member)?;
        }
        // Simulate restoring the three-person tier after 45 effective minutes.
        store::db()?.execute(
            "UPDATE missions SET body=json_set(body,'$.team.carried',2700000) WHERE id=?",
            [&mid],
        )?;
        let prior = status(&mid)?;
        assert_eq!(prior["team"]["due"], true);
        assert_eq!(prior["team"]["started"], 3);
        assert!(change(&mid, "hold", json!({})).is_err());
        tick()?;
        let waiting = status(&mid)?;
        assert_eq!(waiting["team"]["formalRoles"], 3);
        assert_eq!(waiting["team"]["roles"], 4);
        assert!(
            waiting["team"]["headline"]
                .as_str()
                .unwrap()
                .contains("3 人在岗 + D 待启动审计")
        );
        let mut lead = _a;
        lead.digest = text(&workspace::measure(&lead)?, "digest").into();
        complete(lead.clone())?;
        let d = claim("builder")?;
        context(&d)?;
        agent::tool(&d, "forge_first_check", &id(), &first())?;
        context(&d)?;
        agent::tool(
            &d,
            "forge_route_audit",
            &id(),
            &audit(if overlap { "route" } else { "clear" }),
        )?;
        complete(d.clone())?;
        if overlap {
            assert!(change(&mid, "assign", json!({})).is_err());
            assert_eq!(status(&mid)?["team"]["stage"], "correcting");
            let mut a = claim("lead")?;
            assert_eq!(a.thread, lead.thread);
            context(&a)?;
            fs::write(PathBuf::from(&a.path).join("one.txt"), "纠正共同路线")?;
            a.digest = text(&workspace::measure(&a)?, "digest").into();
            complete(a.clone())?;
            let check = claim("builder")?;
            assert_eq!(check.thread, d.thread);
            assert_eq!(context(&check)?["currentCopy"]["digest"], a.digest);
            let mut verdict = audit("clear");
            verdict["need"] = json!("merge");
            agent::tool(&check, "forge_route_audit", &id(), &verdict)?;
            complete(check)?;
        }
        if !overlap {
            assert_eq!(status(&mid)?["team"]["formalRoles"], 3);
            let entrant = claim("builder")?;
            assert_eq!(entrant.thread, d.thread);
            assert_eq!(context(&entrant)?["assignment"]["role"], "builder");
            agent::tool(
                &entrant,
                "forge_contribution",
                &id(),
                &contribution("three.txt"),
            )?;
            complete(entrant)?;
        }
        let after = status(&mid)?["team"].clone();
        assert_eq!(after["formalRoles"], if overlap { 2 } else { 4 });
        assert_eq!(after["started"], 4);
        assert_eq!(
            after["thresholdMs"],
            if overlap { 1200000 } else { 2700000 }
        );
        assert_eq!(after["due"], false);
        assert!(after["tierMs"].as_i64().unwrap() < 60_000);
    }
    Ok(())
}

#[test]
fn ordinary_repair_preserves_the_builder_and_uses_an_independent_second_review() -> Result<()> {
    let (mid, lead) = start()?;
    finish_lead(lead.clone())?;
    let reviewer = claim("review")?;
    let first_view = context(&reviewer)?;
    assert!(first_view["history"].as_array().unwrap().is_empty());
    assert!(!first_view.to_string().contains("旧路线标记"));
    assert!(first_view.get("team").is_none());
    report(
        reviewer.clone(),
        "fail",
        "第二个入口未更新",
        "result.txt 读取不符",
    )?;
    let repair = claim("lead")?;
    assert_eq!(repair.thread, lead.thread);
    assert_eq!(repair.rev, lead.rev + 1);
    let ctx = context(&repair)?;
    assert_eq!(ctx["team"]["formalRoles"], 1);
    assert_eq!(ctx["reviewFeedback"]["work"], reviewer.id);
    finish_lead(repair)?;
    let next = claim("review")?;
    assert_ne!(next.thread, reviewer.thread);
    let view = context(&next)?;
    assert!(view.get("reviewFeedback").is_none());
    assert!(view.get("teamReceipts").is_none());
    report(
        next,
        "pass",
        "原件保留，已实测两个入口",
        "result.txt 内容核对",
    )?;
    let end = status(&mid)?;
    assert_eq!(end["phase"], "delivered");
    assert_eq!(end["team"]["reviews"], 2);
    assert_eq!(end["team"]["formalRoles"], 0);
    Ok(())
}

mod budget;

#[test]
fn scheduler_owns_the_entire_path_from_overrun_to_a_new_review_even_after_a_late_write()
-> Result<()> {
    let (mid, mut a) = start()?;
    let assert_entry = |label: &str, stage: &str| -> Result<()> {
        let state = status(&mid)?;
        let team = &state["team"];
        assert_eq!(team["stage"], stage);
        assert_eq!(team["formalRoles"], 1);
        assert_eq!(team["roles"], 2);
        assert_eq!(team["members"][1]["role"], "auditor");
        assert_eq!(team["auditLabel"], label);
        for field in ["seats", "headline"] {
            assert!(
                text(team, field).contains(&format!("B {label}")),
                "{}",
                team[field]
            );
        }
        for field in ["seats", "headline", "next", "auditLabel"] {
            assert!(!text(team, field).contains(text(&first(), "evidence")));
        }
        Ok(())
    };
    let file = PathBuf::from(&a.path).join("result.txt");
    fs::write(&file, "旧值")?;
    agent::tool(
        &a,
        "forge_message",
        &id(),
        &json!({"text":"无已知错误，不要新增成员","needsAnswer":false}),
    )?;
    store::db()?.execute(
        "UPDATE missions SET body=json_set(body,'$.team.carried',600000) WHERE id=?",
        [&mid],
    )?;
    tick()?;
    assert_entry("待启动审计", "audit")?;
    let b = claim("builder")?;
    assert_ne!(a.thread, b.thread);
    let blind = context(&b)?;
    assert_entry("独立初判中", "audit")?;
    assert!(!blind.to_string().contains("无已知错误"));
    agent::tool(&b, "forge_first_check", &id(), &first())?;
    assert_entry("已交初判，待对照", "audit")?;
    context(&b)?;
    assert_entry("对照审计中", "audit")?;
    agent::tool(&b, "forge_route_audit", &id(), &audit("local"))?;
    assert_entry("已交结论，待收尾", "audit")?;
    complete(b.clone())?;
    assert_entry("已交结论，等 A 收工", "audit")?;
    fs::write(&file, "提交时变化，尚未纠正")?;
    a.digest = text(&workspace::measure(&a)?, "digest").to_owned();
    complete(a.clone())?;
    assert_eq!(status(&mid)?["fixes"], 0);
    let delta = claim("builder")?;
    assert_eq!(b.thread, delta.thread);
    assert_eq!(context(&delta)?["entryCheck"]["phase"], "compare");
    assert_entry("差异复查中", "audit")?;
    assert_eq!(
        fs::read_to_string(PathBuf::from(&delta.path).join("result.txt"))?,
        "提交时变化，尚未纠正"
    );
    agent::tool(&delta, "forge_route_audit", &id(), &audit("route"))?;
    complete(delta)?;
    assert_entry("等 A 纠偏后复查", "correcting")?;
    let mut corrected = claim("lead")?;
    assert_eq!(a.thread, corrected.thread);
    assert_eq!(context(&corrected)?["team"]["stage"], "correcting");
    fs::write(&file, "已经纠偏")?;
    corrected.digest = text(&workspace::measure(&corrected)?, "digest").to_owned();
    complete(corrected)?;
    assert_entry("待启动纠偏复查", "audit")?;
    let check = claim("builder")?;
    assert_eq!(b.thread, check.thread);
    let ctx = context(&check)?;
    assert_eq!(ctx["entryCheck"]["initial"]["rev"], 1);
    assert_entry("纠偏复查中", "audit")?;
    let rechecking = status(&mid)?;
    let next = text(&rechecking["team"], "next");
    assert!(next.contains("原审计者") && next.contains("A 第 2 轮") && !next.contains("初判"));
    assert_eq!(
        fs::read_to_string(PathBuf::from(&check.path).join("result.txt"))?,
        "已经纠偏"
    );
    let mut assessment = audit("clear");
    assessment["remaining"] =
        json!({"file":"result.txt","verification":"分别核对原例和对照","checks":1,"covered":1});
    agent::tool(&check, "forge_route_audit", &id(), &assessment)?;
    complete(check)?;
    assert_entry("待启动试岗", "handoff")?;
    let trial = claim("builder")?;
    assert_entry("试岗中", "handoff")?;
    assert_eq!(trial.thread, b.thread);
    assert_eq!(context(&trial)?["assignment"]["file"], "result.txt");
    assert_eq!(status(&mid)?["team"]["formalRoles"], 1);
    agent::tool(
        &trial,
        "forge_contribution",
        &id(),
        &contribution("result.txt"),
    )?;
    assert_entry("试岗已交回执", "handoff")?;
    complete(trial)?;
    assert_eq!(status(&mid)?["team"]["formalRoles"], 2);
    assert!(status(&mid)?["team"]["auditLabel"].is_null());
    tick()?;
    let integration = claim("lead")?;
    assert_eq!(integration.thread, a.thread);
    let work = context(&integration)?;
    assert_eq!(work["team"]["thresholdMs"], 1_200_000);
    assert_eq!(work["contributions"][0]["file"], "result.txt");
    finish_lead(integration)?;
    let r = claim("review")?;
    assert_ne!(r.thread, a.thread);
    assert_ne!(r.thread, b.thread);
    report(r, "pass", "已核对", "当前成品记录")?;
    let s = status(&mid)?;
    assert_eq!(s["phase"], "delivered");
    assert_eq!(s["fixes"], 1);
    let c = store::db()?;
    for (kind, count) in [
        ("team.due", 1),
        ("team.invited", 1),
        ("team.first", 1),
        ("team.delta", 1),
        ("team.auto_correct", 1),
        ("team.audit", 3),
        ("team.committed", 1),
        ("team.sealed", 1),
    ] {
        let seen = c.query_row(
            "SELECT COUNT(*) FROM mission_log WHERE mission=? AND json_extract(body,'$.event')=?",
            params![mid, kind],
            |r| r.get::<_, i64>(0),
        )?;
        assert_eq!(seen, count, "{kind}");
    }
    Ok(())
}

#[test]
fn capped_team_uses_the_existing_inspector_on_an_exact_snapshot_never_an_old_copy() -> Result<()> {
    for late in [false, true] {
        let mid = setup(
            json!({"mode":"copy","structure":"team","startRoles":2,"maxRoles":2,
            "initialDuties":["lead","inspector"]}),
        )?;
        let inspector = claim("builder")?;
        let mut a = claim("lead")?;
        context(&inspector)?;
        let clear = json!({"status":"clear","advice":"","evidence":"相邻样本核对通过"});
        agent::tool(&inspector, "forge_inspection", &id(), &clear)?;
        complete(inspector.clone())?;
        let target = PathBuf::from(&a.path).join("result.txt");
        fs::write(&target, "第一版")?;
        store::db()?.execute(
            "UPDATE missions SET body=json_set(body,'$.team.carried',1200000) WHERE id=?",
            [&mid],
        )?;
        tick()?;
        let next = claim("builder")?;
        assert_eq!(next.thread, inspector.thread);
        assert_eq!(
            fs::read_to_string(PathBuf::from(&next.path).join("result.txt"))?,
            "第一版"
        );
        assert_eq!(status(&mid)?["team"]["obligation"]["context"], "existing");
        assert_eq!(status(&mid)?["team"]["started"], 2);
        context(&next)?;
        agent::tool(&next, "forge_inspection", &id(), &clear)?;
        complete(next)?;
        assert_eq!(status(&mid)?["team"]["stage"], "internal");
        if late {
            fs::write(&target, "迟到的第二版")?;
        }
        a.digest = text(&workspace::measure(&a)?, "digest").to_owned();
        complete(a)?;
        let s = status(&mid)?;
        assert_eq!(
            s["team"]["stage"],
            if late { "escalated" } else { "working" },
            "{}",
            s["reason"]
        );
        assert!(s["candidate"].is_null());
    }
    Ok(())
}

#[test]
fn all_four_runners_busy_still_reserve_the_audit_before_any_worker_answers() -> Result<()> {
    let mid = setup_with_options(json!({"mode":"copy","structure":"team","startRoles":4,
        "changeScope":{"files":["one.txt","two.txt","result.txt"]}}))?;
    let b = claim("builder")?;
    let c = claim("builder")?;
    let d = claim("builder")?;
    let mut a = claim("lead")?;
    context(&b)?;
    context(&d)?;
    store::db()?.execute(
        "UPDATE missions SET body=json_set(body,'$.team.carried',2700000) WHERE id=?",
        [&mid],
    )?;
    tick()?;
    tick()?;
    let s = status(&mid)?;
    assert_eq!(s["team"]["started"], 5);
    assert_eq!(s["team"]["formalRoles"], 4);
    assert_eq!(s["team"]["obligation"]["stage"], "queued");
    assert_eq!(s["team"]["obligation"]["parallelReceipts"], 3);
    assert_eq!(s["team"]["usedTurns"], 4);
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    agent::tool(&b, "forge_contribution", &id(), &contribution("one.txt"))?;
    complete(b)?;
    let e = claim("builder")?;
    assert_eq!(context(&e)?["entryCheck"]["phase"], "initial");
    agent::tool(&e, "forge_first_check", &id(), &first())?;
    context(&c)?;
    agent::tool(&c, "forge_contribution", &id(), &contribution("two.txt"))?;
    complete(c)?;
    agent::tool(
        &d,
        "forge_inspection",
        &id(),
        &json!({"status":"clear","evidence":"原始两项","advice":""}),
    )?;
    complete(d)?;
    context(&e)?;
    let mut outcome = audit("clear");
    outcome["need"] = json!("wait");
    agent::tool(&e, "forge_route_audit", &id(), &outcome)?;
    complete(e)?;
    a.digest = text(&workspace::measure(&a)?, "digest").to_owned();
    complete(a)?;
    let end = status(&mid)?;
    assert_eq!(end["team"]["formalRoles"], 4);
    assert_eq!(end["team"]["started"], 5);
    assert_eq!(end["team"]["obligation"]["stage"], "resolved");
    assert_eq!(end["team"]["nextThresholdMs"], 5_400_000);
    Ok(())
}

#[test]
fn remaining_work_can_change_the_entry_role_but_cannot_expand_scope() -> Result<()> {
    let (mid, a) = start()?;
    change(&mid, "invite", json!({}))?;
    let b = claim("builder")?;
    context(&b)?;
    agent::tool(&b, "forge_first_check", &id(), &first())?;
    context(&b)?;
    let mut v = audit("clear");
    v["remaining"] =
        json!({"file":"other.txt","checks":3,"covered":2,"verification":"核对两组原件"});
    assert!(agent::tool(&b, "forge_route_audit", &id(), &v).is_err());
    v["remaining"]["file"] = json!("result.txt");
    agent::tool(&b, "forge_route_audit", &id(), &v)?;
    complete(b)?;
    checkpoint(&a)?;
    let s = status(&mid)?;
    assert_eq!(s["team"]["proposal"], json!(["lead", "inspector"]));
    assert_eq!(s["team"]["obligation"]["allocation"]["suggested"], "build");
    assert_eq!(s["team"]["obligation"]["allocation"]["selected"], "inspect");
    assert_eq!(s["team"]["formalRoles"], 1);
    assert!(a.writable());
    change(&mid, "assign", json!({}))?;
    let trial = claim("builder")?;
    let assignment = context(&trial)?["assignment"].clone();
    assert_eq!(assignment["role"], "inspector");
    assert_eq!(
        assignment["coverage"],
        json!({"required":3,"coveredByOthers":2,
        "focusFile":"result.txt","verification":"核对两组原件"})
    );
    assert!(assignment["file"].is_null() && !trial.writable());
    assert!(
        agent::tool(
            &trial,
            "forge_contribution",
            &id(),
            &contribution("result.txt")
        )
        .is_err()
    );
    receipt(&trial, false)?;
    complete(trial)?;
    assert_eq!(status(&mid)?["team"]["formalRoles"], 2);
    Ok(())
}

#[test]
fn an_external_invite_cannot_release_a_newer_draft_under_the_same_revision() -> Result<()> {
    let (mid, a) = start()?;
    change(&mid, "invite", json!({}))?;
    let b = claim("builder")?;
    context(&b)?;
    agent::tool(&b, "forge_first_check", &id(), &first())?;
    context(&b)?;
    agent::tool(&b, "forge_route_audit", &id(), &audit("clear"))?;
    complete(b.clone())?;
    assert!(change(&mid, "assign", json!({})).is_err());
    assert!(change(&mid, "hold", json!({})).is_err());
    fs::write(PathBuf::from(&a.path).join("result.txt"), "提交前修改")?;
    checkpoint(&a)?;
    assert!(change(&mid, "hold", json!({})).is_err());
    let second = claim("builder")?;
    assert_eq!(second.thread, b.thread);
    assert_eq!(context(&second)?["entryCheck"]["phase"], "compare");
    agent::tool(&second, "forge_route_audit", &id(), &audit("local"))?;
    complete(second)?;
    let active = status(&mid)?;
    assert_eq!(active["team"]["stage"], "correction");
    assert_eq!(active["team"]["obligation"]["source"], "controller");
    assert_eq!(active["team"]["started"], 2);
    assert_eq!(active["fixes"], 0);
    Ok(())
}

#[test]
fn preflight_requires_two_distinct_sealed_failures_and_schedules_before_the_next_fix() -> Result<()>
{
    let mid = setup_with_options(json!({"mode":"copy","structure":"team","maxFixes":2,
        "changeScope":{"files":["notes.txt","result.txt"]}}))?;
    let mut c = store::db()?;
    for rev in 1..=2 {
        let mut a = claim("lead")?;
        context(&a)?;
        fs::write(PathBuf::from(&a.path).join("notes.txt"), format!("v{rev}"))?;
        a.digest = text(&workspace::measure(&a)?, "digest").to_owned();
        a.status = "done".into();
        store::save(&c, &mut a)?;
        tick()?;
        let sealed = engine::next_on(&mut c)?.context("缺少封存")?;
        assert_eq!(sealed.status, "publishing");
        engine::run(&sealed)?;
        tick()?;
        tick()?;
        let s = status(&mid)?;
        assert_eq!(s["phase"], "working", "{}", s["reason"]);
        assert_eq!(s["team"]["started"], rev);
        assert!(s["team"]["tierMs"].as_i64().unwrap() < 600_000);
    }
    let s = status(&mid)?;
    assert_eq!(s["team"]["obligation"]["source"], "evidence");
    assert_eq!(s["team"]["obligation"]["failed"][0]["path"], "result.txt");
    assert_eq!(s["team"]["stage"], "audit");
    let b = claim("builder")?;
    let blind = context(&b)?;
    assert!(blind.get("history").is_none());
    agent::tool(&b, "forge_first_check", &id(), &first())?;
    context(&b)?;
    agent::tool(&b, "forge_route_audit", &id(), &audit("local"))?;
    complete(b)?;
    let s = status(&mid)?;
    assert_eq!(s["team"]["stage"], "correcting", "{}", s["reason"]);
    assert_eq!(s["fixes"], 2);
    assert_eq!(claim("lead")?.rev, 3);
    Ok(())
}

#[test]
fn a_hard_team_deadline_stops_a_running_turn_without_releasing_anything() -> Result<()> {
    let mid = setup(json!({"mode":"copy","structure":"team","teamDeadlineAt":now()+3_600_000}))?;
    let a = claim("lead")?;
    let c = store::db()?;
    c.execute(
        "UPDATE missions SET body=json_set(body,'$.team.schedule.deadlineAt',?) WHERE id=?",
        params![now() - 1, mid],
    )?;
    tick()?;
    tick()?;
    let s = status(&mid)?;
    assert_eq!(s["phase"], "cancelled");
    assert!(s["candidate"].is_null());
    assert!(context(&a).is_err());
    assert_eq!(c.query_row("SELECT COUNT(*) FROM mission_log WHERE mission=? AND json_extract(body,'$.event')='team.deadline'",[&mid],|r|r.get::<_,i64>(0))?,1);
    Ok(())
}
