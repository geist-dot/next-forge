//! Team transitions cannot retire a time lock or reissue authority implicitly.
use super::*;

fn pair() -> Result<(String, Work)> {
    let mid =
        setup(json!({"structure":"team","startRoles":2,"initialDuties":["lead","inspector"]}))?;
    let b = claim("builder")?;
    context(&b)?;
    receipt(&b, false)?;
    complete(b)?;
    let a = claim("lead")?;
    context(&a)?;
    Ok((mid, a))
}

fn carry(mid: &str, ms: i64) -> Result<()> {
    store::db()?.execute(
        "UPDATE missions SET body=json_set(body,'$.team.carried',?) WHERE id=?",
        params![ms, mid],
    )?;
    Ok(())
}

fn clear_entry() -> Result<Work> {
    let new = claim("builder")?;
    context(&new)?;
    agent::tool(&new, "forge_first_check", &id(), &first())?;
    context(&new)?;
    agent::tool(&new, "forge_route_audit", &id(), &audit("clear"))?;
    complete(new.clone())?;
    Ok(new)
}

#[test]
fn every_multi_person_tier_fires_at_the_exact_boundary_without_seventh_seat() -> Result<()> {
    // The meter's interval arithmetic is tested independently. Here inject
    // retained work at the tier boundary and use ordinary claims and ticks.
    for (size, three, minutes) in [
        (2, 45, 20),
        (3, 45, 45),
        (3, 60, 60),
        (4, 45, 45),
        (5, 45, 45),
        (6, 45, 45),
    ] {
        let mut roles = vec!["inspector"; size];
        roles[0] = "lead";
        let mid = setup(json!({"mode":"copy","structure":"team","startRoles":size,
            "initialDuties":roles,"maxFixes":1,"threeMinutes":three,"teamTurns":32}))?;
        let mut incumbents = Vec::new();
        for _ in 1..size {
            let member = claim("builder")?;
            context(&member)?;
            receipt(&member, false)?;
            incumbents.push(member.thread.clone());
            complete(member)?;
        }
        let a = claim("lead")?;
        context(&a)?;
        let ms = minutes * 60_000;
        carry(&mid, ms - 1)?;
        tick()?;
        let before = status(&mid)?["team"].clone();
        assert_eq!(before["thresholdMs"], ms);
        assert_eq!(before["tierMs"], ms - 1);
        assert_eq!(before["started"], size);
        assert!(before["obligation"].is_null());
        carry(&mid, ms)?;
        tick()?;
        tick()?;
        let now = status(&mid)?["team"].clone();
        assert_eq!(now["obligation"]["source"], "timer");
        assert_eq!(now["obligation"]["thresholdMs"], ms);
        assert_eq!(now["formalRoles"], size);
        assert_eq!(now["started"], (size + 1).min(6));
        let next = claim("builder")?;
        assert_eq!(incumbents.contains(&next.thread), size == 6);
        let view = context(&next)?;
        if size == 6 {
            assert_eq!(now["obligation"]["context"], "existing");
            assert_eq!(view["assignment"]["role"], "inspector");
        } else {
            assert_eq!(view["entryCheck"]["phase"], "initial");
        }
        assert!(engine::next_on(&mut store::db()?)?.is_none());
        decide(&mid, "cancel", json!({}))?;
    }
    Ok(())
}

#[test]
fn window_release_starts_the_one_queued_entry_without_a_new_signal() -> Result<()> {
    let mid = setup(json!({"mode":"copy","structure":"team","windowTurns":1}))?;
    let a = claim("lead")?;
    carry(&mid, 600_000)?;
    tick()?;
    let queued = status(&mid)?["team"].clone();
    assert_eq!(queued["obligation"]["stage"], "queued");
    assert_eq!(queued["usedTurns"], 1);
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    store::db()?.execute(
        "UPDATE missions SET body=json_set(body,'$.team.used[0]',?) WHERE id=?",
        params![now() - 600_001, mid],
    )?;
    tick()?;
    let b = claim("builder")?;
    assert_ne!(b.thread, a.thread);
    assert_eq!(context(&b)?["entryCheck"]["phase"], "initial");
    let active = status(&mid)?["team"].clone();
    assert_eq!(active["usedTurns"], 2);
    assert_eq!(active["started"], 2);
    assert_eq!(active["obligation"]["id"], queued["obligation"]["id"]);
    assert_eq!(active["obligation"]["work"], b.id);
    Ok(())
}

#[test]
fn crossing_while_changing_jobs_registers_once_before_the_new_receipt() -> Result<()> {
    let (mid, _) = pair()?;
    carry(&mid, 1_199_999)?;
    change(&mid, "reassign", json!({"roles":"lead,builder"}))?;
    let b = claim("builder")?;
    context(&b)?;
    carry(&mid, 1_200_000)?;
    tick()?;
    let pending = status(&mid)?["team"]["obligation"].clone();
    assert_eq!(pending["stage"], "pending");
    assert_eq!(pending["thresholdMs"], 1_200_000);
    agent::tool(&b, "forge_contribution", &id(), &contribution("result.txt"))?;
    complete(b)?;
    tick()?;
    let active = status(&mid)?["team"].clone();
    assert_eq!(active["obligation"]["id"], pending["id"]);
    assert_eq!(active["obligation"]["source"], "timer");
    assert_eq!(active["formalRoles"], 2);
    assert_eq!(active["started"], 3);
    assert_eq!(active["stage"], "audit");
    let guest = claim("builder")?;
    assert_eq!(context(&guest)?["entryCheck"]["phase"], "initial");
    Ok(())
}

#[test]
fn equal_headcount_replacement_preserves_open_tier_until_the_real_decision() -> Result<()> {
    for keep in [true, false] {
        let (mid, _) = pair()?;
        carry(&mid, 1_010_000)?;
        change(&mid, "replace", json!({"roles":"solo,retired"}))?;
        let waiting = status(&mid)?["team"].clone();
        assert_eq!(waiting["replacementFrom"], 2);
        assert_eq!(waiting["tierMs"], 1_010_000);
        assert_eq!(waiting["thresholdMs"], 1_200_000);
        assert_eq!(waiting["formalRoles"], 1);
        let guest = clear_entry()?;
        if keep {
            change(&mid, "assign", json!({"roles":"lead,retired,inspector"}))?;
            let trial = claim("builder")?;
            assert_eq!(guest.thread, trial.thread);
            context(&trial)?;
            receipt(&trial, false)?;
            complete(trial)?;
        } else {
            change(&mid, "hold", json!({}))?;
        }
        let after = status(&mid)?["team"].clone();
        assert!(after["replacementFrom"].is_null());
        assert_eq!(after["tierMs"], if keep { 1_010_000 } else { 0 });
        assert_eq!(after["thresholdMs"], if keep { 1_200_000 } else { 600_000 });
        assert_eq!(after["started"], 3);
        assert_eq!(after["members"][1]["role"], "retired");
    }
    Ok(())
}

#[test]
fn sealing_with_another_controller_does_not_silently_assign_a_on_repair() -> Result<()> {
    let mid =
        setup(json!({"structure":"team","startRoles":2,"initialDuties":["builder","controller"]}))?;
    let b = claim("builder")?;
    context(&b)?;
    agent::tool(
        &b,
        "forge_direction",
        &id(),
        &json!({"plan":"双入口","verification":"核实首个结果","reason":"保留原约定"}),
    )?;
    complete(b)?;
    let a = claim("lead")?;
    context(&a)?;
    finish_lead(a)?;
    let sealed = status(&mid)?["team"].clone();
    assert_eq!(sealed["previousController"], "B");
    assert_eq!(sealed["controller"], "");
    report(
        claim("review")?,
        "fail",
        "只完成一个入口",
        "result.txt 未覆盖第二项",
    )?;
    let a = claim("lead")?;
    assert_eq!(context(&a)?["team"]["controller"], "");
    change(&mid, "invite", json!({}))?;
    clear_entry()?;
    let roles = "lead,retired,inspector";
    assert!(change(&mid, "assign", json!({"roles":roles})).is_err());
    change(&mid, "assign", json!({"roles":roles,"authority":true}))?;
    let trial = claim("builder")?;
    context(&trial)?;
    receipt(&trial, false)?;
    complete(trial)?;
    let t = context(&a)?["team"].clone();
    assert_eq!(t["controller"], "");
    assert_eq!(t["mustAccept"], true);
    agent::tool(
        &a,
        "forge_team_accept",
        &id(),
        &json!({"reason":"核对原主控未决工作","nextAction":"两项均查验"}),
    )?;
    let final_team = context(&a)?["team"].clone();
    assert_eq!(final_team["controller"], "A");
    assert!(final_team["previousController"].is_null());
    Ok(())
}
