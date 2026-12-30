//! Exercise serialized claims, time reminders and roster updates without
//! changing the operator's clock, database, profiles, or current projects.
use super::*;

fn change(mid: &str, which: &str, mut data: Value) -> Result<Value> {
    data["teamVersion"] = status(mid)?["team"]["version"].clone();
    data["decision"] = json!(which);
    data["reason"] = json!("按控制者本轮确认的工作边界处理");
    decide(mid, "team-change", data)
}

fn ctx(w: &Work) -> Result<Value> {
    agent::tool(w, "forge_mission_context", &id(), &json!({}))
}

fn audit(mid: &str) -> Result<Work> {
    change(mid, "invite", json!({}))?;
    let a = claim("builder")?;
    ctx(&a)?;
    agent::tool(
        &a,
        "forge_first_check",
        &id(),
        &json!({"status":"clear","evidence":"正常样本符合原有要求","check":"核对跨入口样本"}),
    )?;
    ctx(&a)?;
    agent::tool(
        &a,
        "forge_route_audit",
        &id(),
        &json!({"outcome":"clear","evidence":"第二入口也符合原要求","action":"检查独立分支","need":"inspect"}),
    )?;
    complete(a.clone())?;
    Ok(a)
}

#[test]
fn all_opening_sizes_obey_real_capacity_and_held_state() -> Result<()> {
    for n in 1..=6 {
        let mid = setup(json!({"structure":"team","startRoles":n,"held":true,
            "maxFixes":if n == 6 { 1 } else { 2 }}))?;
        let t = status(&mid)?["team"].clone();
        assert_eq!(t["roles"], n);
        assert_eq!(t["formalRoles"], n);
        assert_eq!(t["usedTurns"], 0);
        assert_eq!(
            t["thresholdMs"],
            [0, 600000, 1200000, 2700000, 2700000, 2700000, 2700000][n as usize]
        );
        let mut c = store::db()?;
        assert!(engine::next_on(&mut c)?.is_none());
        decide(&mid, "start", json!({}))?;
        for _ in 0..n.min(4) {
            let w = engine::next_on(&mut c)?.context("应当取得本委托成员")?;
            assert_eq!(w.mission, mid);
        }
        assert!(engine::next_on(&mut c)?.is_none(), "不应同时发出第五个回合");
        assert_eq!(status(&mid)?["team"]["usedTurns"], n.min(4));
        decide(&mid, "cancel", json!({}))?;
        assert!(engine::next_on(&mut c)?.is_none());
        assert_eq!(status(&mid)?["team"]["formalRoles"], 0);
    }
    Ok(())
}

#[test]
fn appointment_cannot_survive_revocation_without_a_new_authorization() -> Result<()> {
    let mid = setup(json!({"structure":"team","owner":"external"}))?;
    let lead = claim("lead")?;
    let old = audit(&mid)?;
    change(
        &mid,
        "assign",
        json!({"roles":"builder,controller","authority":true}),
    )?;
    decide(&mid, "revoke", json!({}))?;
    decide(&mid, "resume", json!({}))?;
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    let t = status(&mid)?["team"].clone();
    assert_eq!(t["controller"], "A");
    assert_eq!(t["stage"], "blocked");
    assert!(change(&mid, "retry", json!({})).is_err());
    change(&mid, "retry", json!({"authority":true}))?;
    let b = claim("builder")?;
    assert_eq!(b.id, old.id);
    assert_eq!(ctx(&b)?["assignment"]["role"], "controller");
    agent::tool(
        &b,
        "forge_direction",
        &id(),
        &json!({"plan":"分开两个入口","verification":"对照两个入口","reason":"结果必须同名"}),
    )?;
    complete(b)?;
    assert_eq!(ctx(&lead)?["team"]["controller"], "B");
    Ok(())
}

#[test]
fn retired_auditors_do_not_replenish_slots_or_spend_the_review_reserve() -> Result<()> {
    let mid = setup(json!({"structure":"team","maxFixes":1}))?;
    let lead = claim("lead")?;
    for n in 2..=6 {
        audit(&mid)?;
        change(&mid, "hold", json!({}))?;
        let team = ctx(&lead)?["team"].clone();
        assert_eq!(team["started"], n);
        assert_eq!(team["formalRoles"], 1);
    }
    assert!(change(&mid, "invite", json!({})).is_err());
    assert_eq!(status(&mid)?["team"]["reviews"], 0);
    finish_lead(lead)?;
    report(claim("review")?, "pass", "检查点正确", "已逐项读取")?;
    let end = status(&mid)?;
    assert_eq!(end["phase"], "delivered");
    assert_eq!(end["team"]["started"], 6);
    assert_eq!(end["team"]["reviews"], 1);
    Ok(())
}

fn advance_clock(mid: &str, w: &Work, ms: i64) -> Result<()> {
    let c = store::db()?;
    let start = now() - ms - 500;
    c.execute(
        "UPDATE mission_log SET body=json_set(body,'$.at',?) WHERE mission=?",
        params![start - 30, mid],
    )?;
    c.execute(
        "UPDATE events SET at=? WHERE work=? AND kind='instance.claimed'",
        params![start - 3, w.id],
    )?;
    for (at, kind, v) in [
        (
            start - 2,
            "turn.dispatch",
            json!({"instance":w.instance,"thread":w.thread,"rev":w.rev}),
        ),
        (
            start - 1,
            "turn.accepted",
            json!({"thread":w.thread,"turn":w.turn}),
        ),
        (
            start,
            "turn/started",
            json!({"instance":w.instance,"thread":w.thread,"turn":w.turn,"payload":{}}),
        ),
    ] {
        c.execute(
            "INSERT INTO events(work,rev,at,kind,body) VALUES(?,?,?,?,?)",
            params![w.id, w.rev, at, kind, v.to_string()],
        )?;
    }
    let mut offset = 0;
    while offset < ms {
        let end = (offset + 30_000).min(ms);
        for (at, kind, state) in [
            (offset, "core.request_encoded", ""),
            (offset, "core.response", "created"),
            (end, "core.response", "completed"),
        ] {
            let seq = offset + 1;
            let v = json!({"instance":w.instance,"thread":w.thread,"turn":w.turn,"request":seq,"source":seq,"state":state});
            c.execute(
                "INSERT INTO events(work,rev,at,kind,body) VALUES(?,?,?,?,?)",
                params![w.id, w.rev, start + at, kind, v.to_string()],
            )?;
        }
        offset = end;
    }
    Ok(())
}

#[test]
fn single_worker_watchpoint_is_durable_silent_and_free() -> Result<()> {
    for ms in [179_999, 180_000, 299_999] {
        let mid = setup(json!({"mode":"copy","structure":"team"}))?;
        let lead = claim("lead")?;
        advance_clock(&mid, &lead, ms)?;
        let version = status(&mid)?["team"]["version"].clone();
        tick()?;
        tick()?;
        let after = status(&mid)?;
        let t = &after["team"];
        assert_eq!(t["observation"].is_object(), ms >= 180_000);
        assert_eq!(t["usedTurns"], 1);
        assert_eq!(t["started"], 1);
        assert_eq!(t["version"], version);
        assert!(t["obligation"].is_null());
        assert_eq!(t["nextThresholdMs"], 600_000);
        let history = after["history"].as_array().unwrap();
        assert_eq!(
            history
                .iter()
                .filter(|e| e["event"] == "team.observed")
                .count(),
            usize::from(ms >= 180_000)
        );
        assert!(!history.iter().any(|e| e["event"] == "team.notice"));
    }
    Ok(())
}

#[test]
fn timer_is_independent_of_progress_tool_choice_or_a_recent_patch() -> Result<()> {
    for (elapsed, msg) in [
        (599_999, ""),
        (600_000, ""),
        (600_000, "无需增援，当前路线没有问题"),
        (600_000, "已完成，即将交付"),
    ] {
        let mid = setup(json!({"mode":"copy","structure":"team"}))?;
        let lead = claim("lead")?;
        advance_clock(&mid, &lead, elapsed)?;
        if !msg.is_empty() {
            agent::tool(
                &lead,
                "forge_message",
                &id(),
                &json!({"text":msg,"needsAnswer":false}),
            )?;
        }
        tick()?;
        tick()?;
        let v = status(&mid)?;
        assert_eq!(v["team"]["tierMs"], elapsed, "{}", v["team"]["timing"]);
        if elapsed < 600_000 {
            assert_eq!(v["team"]["started"], 1);
            continue;
        }
        assert_eq!(v["team"]["started"], 2, "{}", v["team"]);
        assert_eq!(v["team"]["formalRoles"], 1);
        assert_eq!(v["team"]["obligation"]["source"], "timer");
        assert!(v["team"]["obligation"]["crossedAt"].is_i64());
        assert!(v["team"]["obligation"]["delayMs"].as_i64().unwrap() >= 0);
        assert!(v["team"]["obligation"]["queuedAt"].is_i64());
        assert_eq!(v["team"]["stage"], "audit");
        assert_eq!(
            v["history"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["event"] == "team.invited")
                .count(),
            1
        );
        assert!(change(&mid, "hold", json!({})).is_err());
        let auditor = claim("builder")?;
        let first = ctx(&auditor)?;
        assert_eq!(first["entryCheck"]["phase"], "initial");
        assert!(first["currentCopy"]["digest"].is_string());
        if !msg.is_empty() {
            assert!(!first.to_string().contains(msg));
        }
    }
    Ok(())
}

#[test]
fn timer_at_handoff_blocks_sealing_and_preserves_an_unavailable_seat() -> Result<()> {
    for (cap, window) in [(1, 12), (6, 1)] {
        let mid =
            setup(json!({"mode":"copy","structure":"team","maxRoles":cap,"windowTurns":window}))?;
        let mut w = claim("lead")?;
        advance_clock(&mid, &w, 600000)?;
        store::record(
            &store::db()?,
            &w,
            "turn/completed",
            json!({"instance":w.instance,"thread":w.thread,"turn":w.turn,"payload":{"status":"completed"}}),
        )?;
        w.status = "done".into();
        w.digest = text(&workspace::measure(&w)?, "digest").into();
        store::save(&store::db()?, &mut w)?;
        tick()?;
        tick()?;
        let v = status(&mid)?;
        assert_eq!(
            v["team"]["stage"],
            if cap == 1 { "escalated" } else { "audit" }
        );
        assert_eq!(v["team"]["started"], if cap == 1 { 1 } else { 2 });
        assert!(engine::next_on(&mut store::db()?)?.is_none());
        assert!(v["candidate"].is_null());
    }
    Ok(())
}

#[test]
fn retry_before_first_dispatch_keeps_an_unbound_seat_but_rejects_unknown_delivery() -> Result<()> {
    for sent in [true, false] {
        let mid = setup(json!({"structure":"team"}))?;
        let _lead = claim("lead")?;
        change(&mid, "invite", json!({}))?;
        let mut c = store::db()?;
        let mut w = engine::next_on(&mut c)?.context("未领取入场审计")?;
        assert!(w.thread.is_empty());
        w.sent = sent;
        w.status = "failed".into();
        store::save(&c, &mut w)?;
        tick()?;
        assert_eq!(status(&mid)?["team"]["stage"], "blocked");
        let next = change(&mid, "retry", json!({}));
        if sent {
            assert!(next.is_err());
            continue;
        }
        next?;
        let fresh = engine::next_on(&mut c)?.context("未能重试未发出的工作")?;
        assert_eq!(fresh.id, w.id);
        assert_eq!(fresh.rev, 2);
        assert!(fresh.thread.is_empty());
        bind_thread(&c, &fresh, &id())?;
        assert_eq!(status(&mid)?["team"]["started"], 2);
    }
    Ok(())
}

#[test]
fn initial_roles_may_shift_command_without_using_an_onboarding_slot() -> Result<()> {
    let mid = setup(json!({"structure":"team","startRoles":3,"held":true,
        "initialDuties":["builder","controller","builder"]}))?;
    let roster = status(&mid)?["team"].clone();
    assert_eq!(roster["seats"], "A 施工 · B 专职主控 · C 施工");
    assert_eq!(roster["controller"], "B");
    assert_eq!(roster["started"], 3);
    assert_eq!(roster["usedTurns"], 0);
    decide(&mid, "cancel", json!({}))?;
    for duties in [
        json!(["lead", "builder"]),
        json!(["lead", "controller", "builder"]),
        json!(["lead", "retired", "builder"]),
        json!(["inspector", "controller", "builder"]),
        json!(["builder", "builder", "inspector"]),
        json!(["lead", "builder", "auditor"]),
    ] {
        assert!(setup(json!({"structure":"team","startRoles":3,"initialDuties":duties})).is_err());
    }
    Ok(())
}

#[test]
fn window_total_and_option_validation_apply_before_dispatch() -> Result<()> {
    for bad in [
        json!({"structure":"team","startRoles":0}),
        json!({"structure":"team","maxRoles":7}),
        json!({"structure":"team","startRoles":2,"review":false}),
        json!({"structure":"team","threeMinutes":44}),
        json!({"structure":"team","windowTurns":0}),
        json!({"structure":"team","teamTurns":3,"startRoles":3}),
        json!({"structure":"team","allowConsult":true}),
        json!({"structure":"team","fourthRole":"builder"}),
    ] {
        assert!(setup(bad).is_err());
    }
    let mid = setup(json!({"structure":"team","startRoles":3,"windowTurns":1}))?;
    claim("builder")?;
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    assert_eq!(status(&mid)?["team"]["recentTurns"], 1);
    let mid = setup(json!({"structure":"team","teamTurns":3,"maxFixes":0}))?;
    claim("lead")?;
    assert!(change(&mid, "invite", json!({})).is_err());
    Ok(())
}
