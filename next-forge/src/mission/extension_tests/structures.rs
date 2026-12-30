//! Drive the actual queue, role tools and sealed candidate. No real accounts.
use super::*;

mod adaptive;
mod early_answer;
mod edge_cases;
mod first_change;
mod inspection_input;
mod related;
mod repair;
mod team_questions;
mod team_roster;
mod team_tools;
mod verification_tests;

fn assert_assignment(state: &Value, expected: &[&str]) {
    let requirements = state["roleRequirements"].as_array().unwrap();
    let people = state["participants"].as_array().unwrap();
    assert_eq!(state["rolesAssigned"], true);
    assert_eq!(state["rolesCovered"], false);
    assert_eq!(requirements.len(), expected.len());
    for role in expected {
        let row = requirements.iter().find(|r| r["role"] == *role).unwrap();
        assert_eq!(row["minimum"], 1);
        assert!(row["assigned"].as_u64().unwrap() >= 1);
        assert_eq!(row["started"], 0);
        assert!(
            people
                .iter()
                .any(|p| p["role"] == *role && p["current"] == true && p["thread"].is_null())
        );
    }
}

fn complete(mut work: Work) -> Result<()> {
    work.status = "done".into();
    store::save(&store::db()?, &mut work)?;
    tick()
}

fn receipt(w: &Work, risk: bool) -> Result<Value> {
    let call = id();
    let args = if risk {
        json!({"status":"risk","evidence":"只核验了一个入口","advice":"从第二个入口实际打开成品"})
    } else {
        json!({"status":"clear","evidence":"两个入口均覆盖","advice":""})
    };
    let r = agent::tool(w, "forge_inspection", &call, &args)?;
    assert_eq!(r, agent::tool(w, "forge_inspection", &call, &args)?);
    assert!(agent::tool(w, "forge_inspection", &id(), &args).is_err());
    Ok(r)
}

fn check(risk: bool) -> Result<()> {
    let work = claim("inspector")?;
    assert!(!work.writable());
    let ctx = agent::tool(&work, "forge_mission_context", &id(), &json!({}))?;
    assert!(ctx["brief"]["originalRequest"].is_string());
    assert!(agent::tool(&work, "forge_verdict", &id(), &json!({})).is_err());
    assert!(agent::tool(&work, "forge_direction", &id(), &json!({})).is_err());
    receipt(&work, risk)?;
    complete(work)
}

fn plan(stage: &str, verification: &str) -> Result<String> {
    let work = claim("controller")?;
    assert!(!work.writable());
    let ctx = agent::tool(&work, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["supervision"]["stage"], stage);
    if stage == "dispatching" || stage == "responding" {
        assert_eq!(ctx["supervision"]["finding"]["status"], "risk");
    }
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    agent::tool(
        &work,
        "forge_direction",
        &id(),
        &json!({
            "plan":"按实际入口检查","verification":verification,"reason":"核对用户场景"
        }),
    )?;
    let actor = work.id.clone();
    complete(work)?;
    Ok(actor)
}

#[test]
fn small_separates_same_controller_from_inspection_and_acceptance() -> Result<()> {
    let mid = setup(json!({"structure":"small","owner":"external","mode":"copy",
        "originalRequest":"\n请检查两个入口  ","userReason":"交付必须实际可用"}))?;
    let initial = status(&mid)?;
    assert_assignment(&initial, &["controller", "inspector", "review"]);
    assert_eq!(initial["controller"]["id"], initial["lead"]["id"]);
    assert_eq!(initial["brief"]["originalRequest"], "\n请检查两个入口  ");
    assert_eq!(initial["brief"]["userReason"], "交付必须实际可用");
    let inspector = claim("inspector")?;
    let builder = claim("lead")?;
    assert!(builder.writable());
    assert_ne!(builder.id, inspector.id);
    assert!(
        builder
            .profile
            .starts_with("[NEXT-FORGE:small:controller]\n")
    );
    assert!(agent::tool(&builder, "forge_delegate", &id(), &json!({"task":"外派"})).is_err());
    receipt(&inspector, false)?;
    complete(inspector)?;
    finish_lead(builder)?;
    let reviewer = claim("review")?;
    assert!(!reviewer.writable());
    assert_ne!(reviewer.id, initial["inspector"]["id"]);
    assert_ne!(reviewer.id, initial["lead"]["id"]);
    let ctx = agent::tool(&reviewer, "forge_mission_context", &id(), &json!({}))?;
    assert!(ctx["history"].as_array().unwrap().is_empty());
    assert!(ctx.get("supervision").is_none());
    assert_eq!(ctx["brief"]["originalRequest"], "\n请检查两个入口  ");
    report(reviewer, "pass", "实际核验", "result.txt")?;
    let end = decide(&mid, "pickup", json!({}))?;
    assert_eq!(end["phase"], "ready");
    assert_eq!(end["rolesCovered"], true);
    decide(
        &mid,
        "approve",
        json!({"confirm":true,"seq":end["candidate"]["seq"],"checks":end["checks"]}),
    )?;
    let end = decide(&mid, "pickup", json!({}))?;
    assert_eq!(end["phase"], "delivered");
    assert_eq!(end["supervision"]["stage"], "finished");
    Ok(())
}

#[test]
fn full_draft_is_audited_before_builder_runs_and_only_final_direction_is_dispatched() -> Result<()>
{
    let mid = setup(
        json!({"structure":"full","mode":"copy","held":true,"originalRequest":"甲乙两个入口"}),
    )?;
    assert_assignment(
        &status(&mid)?,
        &["controller", "inspector", "lead", "review"],
    );
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    decide(&mid, "start", json!({}))?;
    let host = plan("planning", "检查甲")?;
    let inspector = claim("inspector")?;
    let ctx = agent::tool(&inspector, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["supervision"]["decision"]["verification"], "检查甲");
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    receipt(&inspector, true)?;
    complete(inspector)?;
    assert_eq!(host, plan("dispatching", "分别检查甲、乙")?);
    let worker = claim("lead")?;
    assert_ne!(host, worker.id);
    assert!(worker.prompt.contains("分别检查甲、乙"));
    assert_eq!(worker.goal, "只改 result.txt");
    assert_eq!(worker.release_rules.as_ref().unwrap().criteria.len(), 2);
    finish_lead(worker)?;
    report(claim("review")?, "pass", "分别检查", "result.txt")?;
    let end = decide(&mid, "pickup", json!({}))?;
    assert_eq!(end["supervision"]["finding"]["status"], "risk");
    assert_eq!(end["controller"]["id"], host);
    assert_eq!(end["phase"], "delivered");
    Ok(())
}

#[test]
fn progress_risk_targets_only_current_turn_and_ack_is_not_delivery() -> Result<()> {
    let mid = setup(json!({"structure":"small"}))?;
    check(false)?;
    let w = claim("lead")?;
    agent::tool(
        &w,
        "forge_message",
        &id(),
        &json!({"text":"准备只看甲","needsAnswer":false}),
    )?;
    tick()?;
    check(true)?;
    let state = status(&mid)?;
    assert_eq!(state["supervision"]["notice"]["turn"], w.turn);
    assert_eq!(state["supervision"]["notice"]["transport"], "pending");
    assert!(state["supervision"]["response"].is_null());
    let mut answer = json!({"findingId":"旧意见","decision":"采纳","nextAction":"同时核对甲乙"});
    assert!(agent::tool(&w, "forge_response", &id(), &answer).is_err());
    answer["findingId"] = state["supervision"]["finding"]["id"].clone();
    agent::tool(&w, "forge_response", &id(), &answer)?;
    assert!(agent::tool(&w, "forge_response", &id(), &answer).is_err());
    assert_eq!(status(&mid)?["supervision"]["response"]["decision"], "采纳");
    assert_eq!(status(&mid)?["phase"], "working");
    Ok(())
}

#[test]
fn obsolete_observation_does_not_steer_the_latest_plan() -> Result<()> {
    let mid = setup(json!({"structure":"small"}))?;
    let inspector = claim("inspector")?;
    let mut w = claim("lead")?;
    receipt(&inspector, true)?;
    w.plan = "已改为验证两个入口".into();
    store::save(&store::db()?, &mut w)?;
    complete(inspector)?;
    let state = status(&mid)?;
    assert_eq!(state["supervision"]["stage"], "checking");
    assert!(state["supervision"]["notice"].is_null());
    check(false)?;
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    assert_eq!(status(&mid)?["supervision"]["finding"]["status"], "clear");
    Ok(())
}

#[test]
fn missing_inspection_does_not_turn_into_clear_or_free_the_builder() -> Result<()> {
    let mid = setup(json!({"structure":"full"}))?;
    plan("planning", "只检查甲")?;
    let work = claim("inspector")?;
    let old = work.id.clone();
    complete(work)?;
    let state = status(&mid)?;
    assert_eq!(state["phase"], "blocked");
    assert_eq!(state["supervision"]["canRetry"], true);
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    assert!(decide(&mid, "retry-supervision", json!({})).is_err());
    decide(&mid, "retry-supervision", json!({"confirm":true}))?;
    assert_ne!(status(&mid)?["inspector"]["id"], old);
    check(false)?;
    let view = status(&mid)?;
    let inspection = view["roleRequirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["role"] == "inspector")
        .unwrap();
    assert_eq!(inspection["minimum"], 1);
    assert_eq!(inspection["started"], 2);
    decide(&mid, "cancel", json!({}))?;
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    Ok(())
}

#[test]
fn structure_is_explicit_no_inference_and_no_review_bypass() -> Result<()> {
    let old = setup(json!({"prompt":"小任务 full small"}))?;
    assert!(status(&old)?.get("structure").is_none());
    for options in [
        json!({"structure":"auto"}),
        json!({"structure":"small","review":false}),
        json!({"structure":"full","review":false}),
        json!({"structure":"small","allowConsult":true}),
        json!({"originalRequest":"原话"}),
        json!({"structure":"small","originalRequest":"  "}),
    ] {
        assert!(setup(options).is_err());
    }
    Ok(())
}

#[test]
fn thread_cannot_serve_two_roles_or_two_missions_even_after_cancellation() -> Result<()> {
    let first = setup(json!({"structure":"small"}))?;
    let inspector = claim("inspector")?;
    let c = store::db()?;
    let builder = store::load(&c, text(&status(&first)?["lead"], "id"))?;
    assert!(bind_thread(&c, &builder, &inspector.thread).is_err());
    assert!(bind_thread(&c, &inspector, &id()).is_err());
    bind_thread(&c, &inspector, &inspector.thread)?;
    receipt(&inspector, false)?;
    complete(inspector.clone())?;
    decide(&first, "cancel", json!({}))?;
    let previous = status(&first)?;
    assert!(
        previous["participants"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["status"] != "queued")
    );
    let other = execute(&json!({"cmd":"mission_new","op":id(),"structure":"small","mode":"lab"}))?;
    let next = status(text(&other, "id"))?;
    let another = store::load(&c, text(&next["inspector"], "id"))?;
    assert_ne!(another.id, inspector.id);
    assert!(bind_thread(&c, &another, &inspector.thread).is_err());
    assert!(claim("inspector")?.thread != inspector.thread);
    Ok(())
}

#[test]
fn old_review_cannot_satisfy_missing_current_reviewer() -> Result<()> {
    let mid = setup(json!({"mode":"copy","structure":"small","owner":"external"}))?;
    check(false)?;
    finish_lead(claim("lead")?)?;
    let one = claim("review")?;
    report(one.clone(), "fail", "缺一项", "result.txt")?;
    let revision = status(&mid)?;
    assert_eq!(revision["rolesAssigned"], true);
    assert_eq!(revision["rolesCovered"], false);
    check(false)?;
    finish_lead(claim("lead")?)?;
    let two = claim("review")?;
    assert_ne!(one.thread, two.thread);
    report(two.clone(), "pass", "已修正", "result.txt")?;
    let pending = status(&mid)?;
    assert_eq!(pending["phase"], "ready");
    let c = store::db()?;
    c.execute("DELETE FROM mission_participants WHERE work=?", [&two.id])?;
    assert_eq!(status(&mid)?["rolesCovered"], false);
    assert!(decide(&mid, "pickup", json!({})).is_err());
    assert!(
        decide(
            &mid,
            "approve",
            json!({"confirm":true,"seq":pending["candidate"]["seq"],"checks":pending["checks"]})
        )
        .is_err()
    );
    assert_eq!(status(&mid)?["phase"], "ready");
    Ok(())
}
