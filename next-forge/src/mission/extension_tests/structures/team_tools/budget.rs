//! Real mission queue, workspaces, sealed candidates and external pickup.
use super::*;
use std::collections::HashSet;

fn deliver(regular: usize, fixes: usize, limit: usize) -> Result<()> {
    let mut duties = vec!["inspector"; regular];
    duties[0] = if regular == 1 { "solo" } else { "lead" };
    let mid = setup(
        json!({"structure":"team","owner":"external","maxFixes":fixes,
        "startRoles":regular,"initialDuties":duties,"teamTurns":limit,
        "releaseRules":{"criteria":["编号至少为 2","达到目标时编号与目标同奇偶"],
            "files":[{"path":"result.txt","present":true}]}}),
    )?;
    let start = status(&mid)?;
    let b = &start["team"]["budget"];
    assert_eq!(b["reviewReserve"], fixes + 1);
    assert_eq!(b["lockedTurns"], regular);
    assert_eq!(b["requiredTurns"], 1 + fixes * 2 + usize::from(regular > 1));
    let mut threads = HashSet::new();
    let mut jobs = HashSet::new();
    let mut seals = HashSet::new();
    for _ in 1..regular {
        let inspector = claim("builder")?;
        assert!(threads.insert(inspector.thread.clone()));
        assert!(jobs.insert(inspector.id.clone()));
        assert_eq!(context(&inspector)?["assignment"]["role"], "inspector");
        receipt(&inspector, false)?;
        complete(inspector)?;
    }
    let mut owner = String::new();
    let mut previous = Value::Null;
    let rounds = fixes + 1;
    for n in 1..=rounds {
        let a = claim("lead")?;
        let input = context(&a)?;
        assert_eq!(a.rev, n as u64);
        if n == 1 {
            owner = a.thread.clone();
            assert!(threads.insert(owner.clone()));
            assert!(jobs.insert(a.id.clone()));
        } else {
            assert_eq!(a.thread, owner);
            assert_eq!(input["reviewFeedback"]["work"], previous["work"]);
            assert_eq!(input["reviewFeedback"]["seq"], previous["seq"]);
            assert_eq!(input["reviewFeedback"]["checks"], previous["checks"]);
        }
        let denied = json!({"checks":[
            {"criterion":"编号至少为 2","actual":"r3","evidence":"result.txt","status":"pass"},
            {"criterion":"达到目标时编号与目标同奇偶","actual":"r3","evidence":"result.txt","status":"pass"}
        ]});
        assert!(agent::tool(&a, "forge_verdict", &id(), &denied).is_err());
        finish_lead(a)?;
        let sealed = status(&mid)?;
        assert_eq!(sealed["phase"], "reviewing", "{sealed}");
        let seq = sealed["candidate"]["seq"]
            .as_i64()
            .context("缺少封存序号")?;
        assert!(seals.insert(seq));
        let b = &sealed["team"]["budget"];
        assert_eq!(b["lockedTurns"], 1);
        assert_eq!(b["reviewReserve"], rounds - n);
        assert_eq!(b["remainingFixes"], rounds - n);
        assert_eq!(b["reviewAssigned"], n);
        assert_eq!(b["requiredTurns"], (rounds - n) * 2);

        let r = claim("review")?;
        assert!(!r.writable());
        assert!(threads.insert(r.thread.clone()));
        assert!(jobs.insert(r.id.clone()));
        assert_eq!(r.rev, 1);
        let view = context(&r)?;
        assert!(view["history"].as_array().unwrap().is_empty());
        for key in ["reviewFeedback", "teamReceipts", "team", "assignment"] {
            assert!(view.get(key).is_none(), "终审读到旧记录 {key}");
        }
        assert!(agent::tool(&r, "forge_contribution", &id(), &contribution("result.txt")).is_err());
        let file = fs::read_to_string(PathBuf::from(&r.path).join("result.txt"))?;
        let result: usize = file.strip_prefix('r').context("缺少编号")?.parse()?;
        assert_eq!(result, n);
        let pass = [result >= 2, result < 2 || result % 2 == rounds % 2];
        let checks: Vec<Value> = pass.iter().enumerate().map(|(i,ok)| json!({
            "criterion":view["criteria"][i],"actual":file,
            "status":if *ok {"pass"} else {"fail"},
            "evidence":format!("独立读取 result.txt 的编号 {result}，目标 {rounds}，检查条件 {}",i+1)
        })).collect();
        let payload = json!({"checks":checks});
        let call = id();
        let first = agent::tool(&r, "forge_verdict", &call, &payload)?;
        assert_eq!(first, agent::tool(&r, "forge_verdict", &call, &payload)?);
        previous = json!({"work":r.id,"seq":seq,"checks":checks});
        complete(r)?;
        let state = status(&mid)?;
        assert_eq!(state["fixes"], n.min(fixes));
        assert_eq!(state["team"]["usedTurns"], regular - 1 + 2 * n);
        if n < rounds {
            assert_eq!(state["phase"], "working", "{state}");
            assert_eq!(state["team"]["budget"]["lockedTurns"], 1);
            assert_eq!(state["team"]["budget"]["reviewReserve"], rounds - n);
            assert_eq!(
                state["team"]["budget"]["requiredTurns"],
                2 * (rounds - n) - 1
            );
        }
    }
    let ready = decide(&mid, "pickup", json!({}))?;
    assert_eq!(ready["phase"], "ready");
    assert_eq!(ready["candidate"]["seq"], previous["seq"]);
    assert_eq!(ready["checks"], previous["checks"]);
    assert_eq!(jobs.len(), regular + rounds);
    assert_eq!(threads.len(), regular + rounds);
    assert_eq!(seals.len(), rounds);
    decide(
        &mid,
        "approve",
        json!({"confirm":true,"seq":ready["candidate"]["seq"],
        "checks":ready["checks"]}),
    )?;
    let end = decide(&mid, "pickup", json!({}))?;
    assert_eq!(end["phase"], "delivered");
    assert_eq!(end["team"]["started"], regular);
    assert_eq!(end["team"]["reviews"], rounds);
    assert_eq!(end["team"]["usedTurns"], regular - 1 + rounds * 2);
    let taken = PathBuf::from(text(&end["candidate"], "path")).join("project/result.txt");
    assert_eq!(fs::read_to_string(taken)?, format!("r{rounds}"));
    for key in [
        "reviewReserve",
        "remainingFixes",
        "requiredTurns",
        "lockedTurns",
    ] {
        assert_eq!(end["team"]["budget"][key], 0);
    }
    Ok(())
}

#[test]
fn two_distinct_failures_allow_a_third_fresh_review_and_real_pickup() -> Result<()> {
    deliver(1, 2, 24)
}

#[test]
fn five_plus_three_and_six_plus_two_fit_but_nine_never_dispatch() -> Result<()> {
    let err = setup(json!({"structure":"team","startRoles":6,"maxFixes":2})).unwrap_err();
    assert!(err.to_string().contains("缺 1 个对话"), "{err:#}");
    let c = store::db()?;
    assert_eq!(
        c.query_row("SELECT count(*) FROM works", [], |row| row.get::<_, u64>(0))?,
        0
    );
    deliver(5, 2, 11)?;
    deliver(6, 1, 10)
}

#[test]
fn aggregate_floor_and_window_wait_have_different_effects() -> Result<()> {
    let err = setup(json!({"structure":"team","maxFixes":2,"teamTurns":5})).unwrap_err();
    assert!(err.to_string().contains("缺 1 个回合"), "{err:#}");
    deliver(1, 2, 6)?;
    let mid = setup(json!({"structure":"team","windowTurns":1,"teamTurns":9}))?;
    let start = status(&mid)?;
    assert_eq!(start["team"]["budget"]["availableTurns"], 3);
    let a = claim("lead")?;
    let c = store::db()?;
    let m = load(&c, &mid)?;
    let stamp = serde_json::to_value(&m)?["team"]["used"][0]
        .as_i64()
        .unwrap();
    let held = context(&a)?;
    assert_eq!(held["team"]["budget"]["nextUnlockAt"], stamp + 600_000);
    assert_eq!(held["team"]["budget"]["availableTurns"], 3);
    change(&mid, "invite", json!({}))?;
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    let state = status(&mid)?;
    let b = &state["team"]["budget"];
    assert_eq!(b["usedTurns"], 1);
    assert_eq!(b["lockedTurns"], 1);
    assert_eq!(b["requiredTurns"], 7);
    assert_eq!(b["availableTurns"], 0);
    c.execute(
        "UPDATE missions SET body=json_set(body,'$.team.used[0]',?) WHERE id=?",
        params![now() - 600_001, mid],
    )?;
    claim("builder")?;
    let b = status(&mid)?["team"]["budget"].clone();
    assert_eq!(b["usedTurns"], 2);
    assert_eq!(b["lockedTurns"], 0);
    assert_eq!(b["availableTurns"], 0);
    Ok(())
}

#[test]
fn exhausted_review_offers_only_affordable_extensions_and_replay_is_free() -> Result<()> {
    for (limit, max) in [(3, 0), (4, 1)] {
        let mid = setup(json!({"structure":"team","maxFixes":0,"teamTurns":limit}))?;
        round("fail", "首版编号不足")?;
        let stopped = status(&mid)?;
        assert_eq!(stopped["phase"], "blocked");
        assert_eq!(stopped["extension"]["maxAdd"], max);
        assert!(execute(&extend(&stopped, max + 1)).is_err());
        assert_eq!(status(&mid)?["team"]["budget"], stopped["team"]["budget"]);
        if max == 0 {
            continue;
        }
        let op = extend(&stopped, 1);
        let receipt = execute(&op)?;
        assert_eq!(receipt, execute(&op)?);
        let state = status(&mid)?;
        assert_eq!(state["fixes"], 1);
        assert_eq!(state["team"]["budget"]["lockedTurns"], 1);
        assert_eq!(state["team"]["budget"]["reviewReserve"], 1);
        assert_eq!(state["team"]["budget"]["availableTurns"], 0);
        round("pass", "二次独立核对编号符合要求")?;
        assert_eq!(status(&mid)?["phase"], "delivered");
    }
    Ok(())
}

#[test]
fn attachment_and_manual_rework_protect_new_reviewers_once() -> Result<()> {
    for peer in [false, true] {
        let mid = setup(json!({"structure":"team","peer":peer,"maxFixes":1,
            "teamTurns":if peer {5} else {4},"owner":"external"}))?;
        if peer {
            decide(&mid, "submit", json!({"name":"case.md","text":"first"}))?;
        }
        round("pass", "首版按原件要求通过")?;
        let old = status(&mid)?;
        assert_eq!(old["phase"], "ready");
        assert_eq!(old["team"]["budget"]["remainingFixes"], 1);
        assert_eq!(old["team"]["budget"]["reviewReserve"], 1);
        assert_eq!(old["team"]["budget"]["requiredTurns"], 2);
        if peer {
            decide(&mid, "pause", json!({}))?;
            decide(&mid, "submit", json!({"name":"case.md","text":"second"}))?;
            let changed = status(&mid)?;
            assert_eq!(changed["team"]["budget"]["requiredTurns"], 2);
            assert_eq!(changed["team"]["budget"]["lockedTurns"], 0);
            decide(&mid, "resume", json!({}))?;
            tick()?;
        } else {
            decide(&mid, "rework", json!({"text":"重新核验编号和第二入口"}))?;
        }
        let state = status(&mid)?;
        assert_eq!(state["fixes"], 1);
        assert_eq!(state["team"]["budget"]["remainingFixes"], 0);
        assert_eq!(state["team"]["budget"]["reviewReserve"], 1);
        assert_eq!(state["team"]["budget"]["lockedTurns"], 1);
        assert_eq!(state["team"]["budget"]["requiredTurns"], 1);
        assert!(state["reviewer"].is_null());
        round("pass", "新版重新读取并通过")?;
        let new = decide(&mid, "pickup", json!({}))?;
        assert_ne!(new["candidate"]["seq"], old["candidate"]["seq"]);
        assert_ne!(new["reviewer"]["id"], old["reviewer"]["id"]);
        assert_eq!(new["team"]["reviews"], 2);
        assert_eq!(new["team"]["usedTurns"], 4);
        assert_eq!(new["fixes"], 1);
    }
    Ok(())
}

fn audit_once(mid: &str, outcome: &str) -> Result<Work> {
    change(mid, "invite", json!({}))?;
    let w = claim("builder")?;
    context(&w)?;
    agent::tool(&w, "forge_first_check", &id(), &first())?;
    context(&w)?;
    agent::tool(&w, "forge_route_audit", &id(), &audit(outcome))?;
    complete(w.clone())?;
    Ok(w)
}

#[test]
fn solo_to_team_requires_an_affordable_review_even_after_shrinking() -> Result<()> {
    for limit in [8, 9] {
        let mid = setup(json!({"structure":"team","review":false,"teamTurns":limit}))?;
        let a = claim("lead")?;
        let budget = context(&a)?["team"]["budget"].clone();
        assert_eq!(budget["reviewReserve"], 0);
        if limit == 8 {
            let err = change(&mid, "invite", json!({})).unwrap_err();
            assert!(err.to_string().contains("缺 1 个回合"), "{err:#}");
            assert_eq!(status(&mid)?["team"]["started"], 1);
            continue;
        }
        let newcomer = audit_once(&mid, "clear")?;
        let staged = status(&mid)?;
        assert_eq!(staged["team"]["budget"]["reviewReserve"], 3);
        assert_eq!(staged["team"]["budget"]["availableTurns"], 0);
        change(&mid, "assign", json!({"roles":"lead,inspector"}))?;
        let b = claim("builder")?;
        assert_eq!(b.thread, newcomer.thread);
        context(&b)?;
        receipt(&b, false)?;
        complete(b)?;
        assert_eq!(context(&a)?["team"]["review"], true);
        change(&mid, "reassign", json!({"roles":"solo,retired"}))?;
        let after = context(&a)?;
        assert_eq!(after["team"]["formalRoles"], 1);
        assert_eq!(after["team"]["review"], true);
        finish_lead(a)?;
        let review = claim("review")?;
        assert_ne!(review.thread, newcomer.thread);
        report(review, "pass", "已核对原件", "独立读取 result.txt")?;
        let end = decide(&mid, "pickup", json!({}))?;
        assert_eq!(end["phase"], "delivered");
        assert_eq!(end["team"]["budget"]["reviewReserve"], 0);
        assert_eq!(end["team"]["budget"]["remainingFixes"], 0);
    }
    Ok(())
}

#[test]
fn one_early_correction_releases_one_identity_instead_of_refunding_retired_members() -> Result<()> {
    let mid = setup(json!({"structure":"team","review":false,"teamTurns":24}))?;
    let mut a = claim("lead")?;
    for _ in 0..3 {
        audit_once(&mid, "clear")?;
        change(&mid, "hold", json!({}))?;
        context(&a)?;
    }
    let fifth = audit_once(&mid, "local")?;
    let before = status(&mid)?;
    assert_eq!(before["team"]["started"], 5);
    assert_eq!(before["team"]["budget"]["regularLimit"], 5);
    fs::write(PathBuf::from(&a.path).join("result.txt"), "r1")?;
    a.digest = text(&workspace::measure(&a)?, "digest").to_owned();
    complete(a)?;
    change(&mid, "correct", json!({}))?;
    let mut fixed = claim("lead")?;
    context(&fixed)?;
    fs::write(PathBuf::from(&fixed.path).join("result.txt"), "r2")?;
    fixed.digest = text(&workspace::measure(&fixed)?, "digest").to_owned();
    complete(fixed)?;
    let original = claim("builder")?;
    assert_eq!(fifth.thread, original.thread);
    context(&original)?;
    agent::tool(&original, "forge_route_audit", &id(), &audit("clear"))?;
    complete(original)?;
    change(&mid, "hold", json!({}))?;
    let after = status(&mid)?;
    assert_eq!(after["fixes"], 1);
    assert_eq!(after["team"]["review"], true);
    assert_eq!(after["team"]["budget"]["reviewReserve"], 2);
    assert_eq!(after["team"]["budget"]["regularLimit"], 6);
    assert_eq!(after["team"]["started"], 5);
    change(&mid, "invite", json!({}))?;
    assert_eq!(status(&mid)?["team"]["started"], 6);
    Ok(())
}

#[test]
fn machine_failure_uses_one_correction_and_no_independent_identity() -> Result<()> {
    use super::super::verification_tests as machine;
    let mut request = machine::request()?;
    request["structure"] = json!("team");
    request["teamTurns"] = json!(6);
    let mid = machine::staged(request)?;
    machine::sample(&mid, true)?;
    let failed = status(&mid)?;
    assert_eq!(failed["fixes"], 1);
    assert_eq!(failed["team"]["reviews"], 0);
    assert_eq!(failed["team"]["budget"]["remainingFixes"], 1);
    assert_eq!(failed["team"]["budget"]["reviewReserve"], 2);
    assert_eq!(failed["team"]["budget"]["lockedTurns"], 1);
    let fixed = claim("lead")?;
    let feedback = context(&fixed)?;
    assert!(feedback["verificationFeedback"].is_object());
    finish_lead(fixed)?;
    machine::sample(&mid, false)?;
    report(
        claim("review")?,
        "pass",
        "样例通过",
        "再次独立读取 result.txt 并核对复验",
    )?;
    let end = decide(&mid, "pickup", json!({}))?;
    assert_eq!(end["phase"], "delivered");
    assert_eq!(end["team"]["reviews"], 1);
    assert_eq!(end["team"]["usedTurns"], 3);
    Ok(())
}

#[test]
fn replacing_a_member_keeps_the_departed_identity_and_preserves_review_slots() -> Result<()> {
    for limit in [9, 10] {
        let mid = setup(json!({"structure":"team","startRoles":2,"teamTurns":limit,
            "initialDuties":["lead","inspector"]}))?;
        let old = claim("builder")?;
        context(&old)?;
        receipt(&old, false)?;
        complete(old.clone())?;
        let a = claim("lead")?;
        context(&a)?;
        let before = status(&mid)?;
        assert_eq!(before["team"]["budget"]["availableTurns"], limit - 7);
        let replacement = change(&mid, "replace", json!({"roles":"solo,retired"}));
        if limit == 9 {
            assert!(replacement.is_err());
            let untouched = status(&mid)?;
            assert_eq!(untouched["team"]["started"], 2);
            assert_eq!(untouched["team"]["formalRoles"], 2);
            assert_eq!(untouched["team"]["members"][1]["role"], "inspector");
            continue;
        }
        replacement?;
        let staged = status(&mid)?;
        assert_eq!(staged["team"]["started"], 3);
        assert_eq!(staged["team"]["members"][1]["role"], "retired");
        assert_eq!(staged["team"]["members"][2]["role"], "auditor");
        assert_eq!(staged["team"]["budget"]["reviewReserve"], 3);
        assert_eq!(staged["team"]["budget"]["availableTurns"], 0);
        let incoming = claim("builder")?;
        assert_ne!(incoming.thread, old.thread);
        assert_eq!(context(&incoming)?["entryCheck"]["phase"], "initial");
        // A missing receipt may only be retried when one additional real
        // model turn can be purchased, never at the expense of the reserve.
        complete(incoming)?;
        assert!(change(&mid, "retry", json!({})).is_err());
        assert_eq!(status(&mid)?["team"]["budget"]["lockedTurns"], 0);
    }
    Ok(())
}

#[test]
fn deadline_uses_real_window_bounds_without_treating_worker_limit_as_an_estimate() -> Result<()> {
    for invalid in [
        json!({"structure":"team","teamDeadlineAt":now()-1}),
        json!({"structure":"team","teamDeadlineAt":true}),
        json!({"structure":"team","teamEstimatesMs":{"lead":0}}),
        json!({"structure":"team","teamEstimatesMs":{"unrecognized":1}}),
        json!({"structure":"team","teamEstimatesMs":{"review":false}}),
        json!({"structure":"team","windowTurns":1,"teamDeadlineAt":now()+300_000}),
        json!({"structure":"team","maxFixes":2,"teamDeadlineAt":now()+300_000,
            "teamEstimatesMs":{"review":120_000}}),
    ] {
        assert!(setup(invalid).is_err());
        assert_eq!(
            store::db()?.query_row("SELECT count(*) FROM works", [], |r| r.get::<_, u64>(0))?,
            0
        );
    }
    // All six turns fit in a single window. A per-worker kill switch is
    // deliberately much longer than the mission. It conveys no duration.
    let deadline = now() + 300_000;
    let mid = setup(json!({"structure":"team","teamDeadlineAt":deadline,
        "timeLimitMs":3600_000,"teamTurns":6,"windowTurns":6}))?;
    let b = status(&mid)?["team"]["budget"].clone();
    assert_eq!(b["deadlineAt"], deadline);
    assert_eq!(b["forecast"]["incomplete"], true);
    assert_eq!(b["forecast"]["warning"], Value::Null);
    assert_eq!(b["forecast"]["jobs"].as_array().unwrap().len(), 6);
    assert_eq!(b["reviewReserve"], 3);
    Ok(())
}

#[test]
fn a_late_invitation_cannot_displace_the_three_remaining_reviews() -> Result<()> {
    // Single opening path 3 * (lead 20s + review 50s) = 210s. Even with
    // full overlap, audit + trial + integration + protected tail needs 390s.
    let mid = setup(json!({"structure":"team","teamDeadlineAt":now()+300_000,
        "teamEstimatesMs":{"lead":20_000,"review":50_000,"audit":90_000,"member":90_000}}))?;
    let first = status(&mid)?;
    let f = &first["team"]["budget"]["forecast"];
    assert_eq!(f["incomplete"], false);
    assert_eq!(
        f["finishAt"].as_i64().unwrap() - f["at"].as_i64().unwrap(),
        210_000
    );
    assert_eq!(first["team"]["canInvite"], false);
    let a = claim("lead")?;
    let err = change(&mid, "invite", json!({})).unwrap_err();
    assert!(err.to_string().contains("截止时间"), "{err:#}");
    assert_eq!(status(&mid)?["team"]["started"], 1);
    context(&a)?;
    finish_lead(a)?;
    assert_eq!(status(&mid)?["team"]["budget"]["reviewReserve"], 2);
    report(
        claim("review")?,
        "pass",
        "内容符合要求",
        "核对封存版 result.txt",
    )?;
    assert_eq!(status(&mid)?["phase"], "delivered");
    Ok(())
}

#[test]
fn parallel_batches_and_rolling_windows_keep_the_integration_barrier() -> Result<()> {
    let mid = setup(json!({"structure":"team","startRoles":6,"maxFixes":1,
        "windowTurns":4,"teamEstimatesMs":{"lead":10_000,"member":10_000,"review":20_000}}))?;
    let b = status(&mid)?["team"]["budget"].clone();
    let parallel = b["parallelLimit"].as_u64().unwrap() as usize;
    assert!((1..=4).contains(&parallel));
    let f = &b["forecast"];
    let at = f["at"].as_i64().unwrap();
    let jobs = f["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 10);
    assert_eq!(jobs.iter().filter(|job| job[1] == at).count(), parallel);
    assert_eq!(jobs[4][1], at + 600_000);
    assert_eq!(jobs[6][0], "lead");
    assert_eq!(jobs[7][0], "review");
    assert_eq!(jobs[8][0], "lead");
    assert_eq!(jobs[9][0], "review");
    let done = jobs[..6]
        .iter()
        .map(|job| job[2].as_i64().unwrap())
        .max()
        .unwrap();
    assert!(jobs[6][1].as_i64().unwrap() >= done);
    for pair in jobs[6..].windows(2) {
        assert!(pair[1][1].as_i64().unwrap() >= pair[0][2].as_i64().unwrap());
    }
    for _ in 0..parallel {
        claim("builder")?;
    }
    let busy = status(&mid)?["team"]["budget"].clone();
    assert_eq!(busy["parallelUsed"], parallel);
    assert_eq!(busy["parallelFree"], 0);
    assert_eq!(
        busy["waitReason"],
        if parallel == 4 { "window" } else { "parallel" }
    );
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    Ok(())
}

#[test]
fn deadline_fences_new_claims_and_dispatch_and_the_host_cancels_once() -> Result<()> {
    let mid = setup(json!({"structure":"team","startRoles":2,"teamDeadlineAt":now()+600_000}))?;
    let mut c = store::db()?;
    let w = engine::next_on(&mut c)?.context("缺少待启动回合")?;
    c.execute(
        "UPDATE missions SET body=json_set(body,'$.team.schedule.deadlineAt',?) WHERE id=?",
        params![now() - 1, mid],
    )?;
    assert!(engine::next_on(&mut c)?.is_none());
    assert!(team::dispatch(&c, &w, &w).is_err());
    assert_eq!(status(&mid)?["team"]["budget"]["deadlinePassed"], true);
    tick()?;
    tick()?;
    let end = status(&mid)?;
    assert_eq!(end["phase"], "cancelled");
    assert_eq!(end["team"]["usedTurns"], 1);
    assert_eq!(end["team"]["budget"]["lockedTurns"], 0);
    assert_eq!(end["team"]["budget"]["reviewReserve"], 0);
    assert_eq!(
        end["history"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["event"] == "team.deadline")
            .count(),
        1
    );
    Ok(())
}

#[test]
fn technical_retry_and_extra_evidence_cost_a_turn_but_never_a_fix() -> Result<()> {
    for (retry, limit) in [(false, 9), (true, 9), (false, 10), (true, 10)] {
        let mid = setup(json!({"structure":"team","teamTurns":limit}))?;
        let _a = claim("lead")?;
        change(&mid, "invite", json!({}))?;
        let initial = claim("builder")?;
        context(&initial)?;
        agent::tool(&initial, "forge_first_check", &id(), &first())?;
        context(&initial)?;
        if !retry {
            agent::tool(&initial, "forge_route_audit", &id(), &audit("insufficient"))?;
        }
        complete(initial.clone())?;
        let before = status(&mid)?;
        assert_eq!(before["team"]["budget"]["retryTurns"], usize::from(retry));
        let res = if retry {
            change(&mid, "retry", json!({}))
        } else {
            change(
                &mid,
                "resolve",
                json!({"revise":"新增第二入口核查记录，重新比对两个样本"}),
            )
        };
        if limit == 9 {
            let err = res.unwrap_err();
            assert!(err.to_string().contains("缺 1 个回合"), "{err:#}");
            assert_eq!(status(&mid)?["team"]["budget"], before["team"]["budget"]);
            continue;
        }
        res?;
        let waiting = status(&mid)?;
        assert_eq!(waiting["team"]["budget"]["lockedTurns"], 1);
        assert_eq!(waiting["team"]["budget"]["retryTurns"], 0);
        let check = claim("builder")?;
        assert_eq!(check.thread, initial.thread);
        assert_eq!(context(&check)?["entryCheck"]["phase"], "compare");
        agent::tool(&check, "forge_route_audit", &id(), &audit("clear"))?;
        complete(check)?;
        let after = status(&mid)?;
        assert_eq!(after["fixes"], 0);
        assert_eq!(after["team"]["started"], 2);
        let b = &after["team"]["budget"];
        assert_eq!(b["remainingFixes"], 2);
        assert_eq!(b["reviewReserve"], 3);
        assert_eq!(b["usedTurns"], 3);
        assert_eq!(b["lockedTurns"], 0);
        assert_eq!(b["availableTurns"], 0);
    }
    Ok(())
}

#[test]
fn interrupted_review_keeps_its_slot_and_reports_the_cost_of_replacing_it() -> Result<()> {
    for regular in [1usize, 5] {
        let mut duties = vec!["inspector"; regular];
        duties[0] = if regular == 1 { "solo" } else { "lead" };
        let mid = setup(
            json!({"structure":"team","teamTurns":if regular==1 {6}else{11},
            "startRoles":regular,"initialDuties":duties}),
        )?;
        for _ in 1..regular {
            let b = claim("builder")?;
            context(&b)?;
            receipt(&b, false)?;
            complete(b)?;
        }
        let a = claim("lead")?;
        context(&a)?;
        finish_lead(a)?;
        let review = claim("review")?;
        context(&review)?;
        // A completed transport without a report cannot satisfy a review.
        complete(review)?;
        let blocked = status(&mid)?;
        assert_eq!(blocked["phase"], "blocked");
        let b = &blocked["team"]["budget"];
        assert_eq!(b["remainingFixes"], 2);
        assert_eq!(b["reviewAssigned"], 1);
        assert_eq!(b["reviewReserve"], 3);
        assert_eq!(b["missingTurns"], usize::from(regular == 1));
        assert_eq!(b["missingConversations"], usize::from(regular == 5));
        assert!(engine::next_on(&mut store::db()?)?.is_none());
        assert!(decide(&mid, "pickup", json!({})).is_err());
    }
    Ok(())
}
