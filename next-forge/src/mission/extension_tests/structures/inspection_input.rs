//! Drive the same public notifications, tool transactions and queue as a live turn.
use super::first_change::{change, context, send};
use super::*;

fn messages<'a>(view: &'a Value, event: &str) -> Vec<&'a Value> {
    view["history"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["event"] == event)
        .map(|e| &e["data"])
        .collect()
}

fn publish(lead: &Work, kind: &str, text: &str) -> Result<()> {
    send(
        lead,
        "item/completed",
        json!({"item":{"id":id(),"type":kind,"text":text}}),
    )
}

fn progress(lead: &Work, text: &str) -> Result<()> {
    agent::tool(
        lead,
        "forge_message",
        &id(),
        &json!({"text":text,"needsAnswer":false}),
    )?;
    Ok(())
}

#[test]
fn first_read_combines_public_updates_and_keeps_replaced_evidence_for_inspector() -> Result<()> {
    for structure in ["small", "full"] {
        let mid = setup(json!({"structure":structure,"mode":"copy"}))?;
        if structure == "full" {
            plan("planning", "核验旧入口")?;
            check(true)?;
            plan("dispatching", "核验两个入口")?;
        } else {
            check(false)?;
        }
        let lead = claim("lead")?;
        publish(&lead, "agentMessage", "旧入口异常")?;
        tick()?;
        let inspector = claim("inspector")?;
        let initial = status(&mid)?;
        assert_eq!(
            initial["supervision"]["inspectionProgress"]["state"],
            "awaitingRead"
        );
        let epoch = initial["epoch"].clone();
        let start = messages(&initial, "supervision.started")
            .pop()
            .unwrap()
            .clone();
        assert_eq!(start["observation"]["publicMessage"], "旧入口异常");
        assert_eq!(
            context(&lead)?["supervision"]["observations"],
            start["observation"]
        );
        publish(&lead, "plan", "复测两个入口")?;
        progress(&lead, "已定位问题")?;
        publish(&lead, "agentMessage", "两处均已修复")?;
        tick()?;
        let before = status(&mid)?;
        let waiting = &before["supervision"]["inspectionProgress"];
        assert_eq!(waiting["state"], "awaitingRead");
        assert_eq!(
            waiting["changedFields"],
            json!(["plan", "progress", "publicMessage"])
        );
        assert_eq!(waiting["merged"], false);
        assert!(waiting["readAt"].is_null());
        assert!(text(waiting, "summary").contains("待一并核查"));
        assert_eq!(status(&mid)?, before);
        let first = context(&inspector)?;
        let reading = status(&mid)?["supervision"]["inspectionProgress"].clone();
        assert_eq!(reading["state"], "checking");
        assert_eq!(reading["merged"], true);
        assert_eq!(reading["changedFields"], json!([]));
        assert!(reading["readAt"].is_i64());
        let state = &first["supervision"];
        let obs = &state["observations"];
        assert_eq!(obs["publicMessage"], "两处均已修复");
        assert_eq!(
            serde_json::from_str::<Value>(text(obs, "plan"))?["text"],
            "复测两个入口"
        );
        assert_eq!(obs["progress"], "已定位问题");
        assert_eq!(
            state["previousObservations"],
            json!({"publicMessage":"旧入口异常"})
        );
        assert_eq!(context(&inspector)?["supervision"], *state);
        assert!(
            context(&lead)?["supervision"]
                .get("previousObservations")
                .is_none()
        );
        receipt(&inspector, false)?;
        let submitted = status(&mid)?;
        assert_eq!(
            submitted["supervision"]["inspectionProgress"]["state"],
            "reported"
        );
        assert_eq!(
            submitted["supervision"]["finding"],
            initial["supervision"]["finding"]
        );
        complete(inspector.clone())?;
        tick()?;
        let current = status(&mid)?;
        assert_eq!(current["epoch"], epoch);
        assert_eq!(current["supervision"]["stage"], "working");
        assert!(current["supervision"].get("inspectionProgress").is_none());
        assert_eq!(
            messages(&current, "supervision.started").pop().unwrap(),
            &start
        );
        assert!(messages(&current, "supervision.superseded").is_empty());
        let merges = messages(&current, "supervision.merged");
        assert_eq!(merges.len(), 1);
        assert_eq!(
            merges[0]["fields"],
            json!(["plan", "progress", "publicMessage"])
        );
        assert_eq!(merges[0]["work"], inspector.id);
        assert_eq!(merges[0]["rev"], inspector.rev);
        assert_eq!(merges[0]["leadRev"], lead.rev);
        assert_eq!(merges[0]["observationSha256"], hash(obs.to_string()));
        assert!(merges[0]["readAt"].is_i64());
        assert_eq!(
            merges[0]["readAt"],
            current["supervision"]["finding"]["readAt"]
        );
        assert_eq!(
            current["supervision"]["inspectionCounts"],
            json!({"scheduled":2,"merged":1,"superseded":0,"partial":false})
        );
        assert!(!merges[0].to_string().contains("已修复"));
        assert!(engine::next_on(&mut store::db()?)?.is_none());
        finish_lead(store::load(&store::db()?, &lead.id)?)?;
        let review = claim("review")?;
        assert!(context(&review)?.get("supervision").is_none());
        report(review, "pass", "两个入口", "result.txt")?;
        assert_eq!(status(&mid)?["phase"], "delivered");
    }
    Ok(())
}

#[test]
fn first_read_sees_silent_file_change_but_later_progress_requires_a_fresh_report() -> Result<()> {
    let mid = setup(json!({"structure":"small"}))?;
    assert_eq!(
        status(&mid)?["supervision"]["inspectionProgress"]["state"],
        "queued"
    );
    let inspector = claim("inspector")?;
    let lead = claim("lead")?;
    send(&lead, "item/completed", change("result.txt"))?;
    let first = context(&inspector)?;
    let obs = &first["supervision"]["observations"];
    assert_eq!(obs["firstFileChange"]["files"], json!(["result.txt"]));
    assert!(!first.to_string().contains("PATCH_SENTINEL"));
    progress(&lead, "已改变写入顺序")?;
    publish(&lead, "agentMessage", "正在补验")?;
    let changed = status(&mid)?["supervision"]["inspectionProgress"].clone();
    assert_eq!(
        changed["changedFields"],
        json!(["progress", "publicMessage"])
    );
    assert!(text(&changed, "summary").contains("重查"));
    assert!(!changed.to_string().contains("正在补验"));
    assert_eq!(context(&inspector)?["supervision"], first["supervision"]);
    receipt(&inspector, true)?;
    complete(inspector.clone())?;
    let newest = claim("inspector")?;
    let reopened = status(&mid)?["supervision"]["inspectionProgress"].clone();
    assert_eq!(reopened["rev"], newest.rev);
    assert_eq!(reopened["state"], "awaitingRead");
    assert_eq!(reopened["merged"], false);
    assert_eq!(newest.rev, inspector.rev + 1);
    let input = context(&newest)?;
    assert_eq!(
        input["supervision"]["observations"]["publicMessage"],
        "正在补验"
    );
    assert_eq!(
        input["supervision"]["observations"]["firstFileChange"],
        obs["firstFileChange"]
    );
    assert!(input["supervision"].get("previousObservations").is_none());
    receipt(&newest, false)?;
    complete(newest)?;
    tick()?;
    let current = status(&mid)?;
    assert_eq!(current["supervision"]["finding"]["status"], "clear");
    assert_eq!(messages(&current, "supervision.merged").len(), 1);
    assert_eq!(messages(&current, "supervision.superseded").len(), 1);
    let replaced = messages(&current, "supervision.superseded")[0];
    assert_eq!(replaced["fields"], json!(["progress", "publicMessage"]));
    assert_eq!(
        replaced["report"]["readAt"],
        messages(&current, "supervision.merged")[0]["readAt"]
    );
    assert_eq!(
        current["supervision"]["inspectionCounts"],
        json!({"scheduled":2,"merged":1,"superseded":1,"partial":false})
    );
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    Ok(())
}

#[test]
fn unauthorised_or_rolled_back_reads_cannot_consume_the_first_read() -> Result<()> {
    let mid = setup(json!({"structure":"small","held":true}))?;
    decide(&mid, "start", json!({}))?;
    let inspector = claim("inspector")?;
    let lead = claim("lead")?;
    progress(&lead, "开始核对")?;
    let mut stale = inspector.clone();
    stale.turn = id();
    assert!(context(&stale).is_err());
    let mut wrong = lead.clone();
    wrong.duty = "inspector".into();
    assert!(context(&wrong).is_err());
    let before = status(&mid)?;
    let aborted: Result<()> = store::tx(|c| {
        let mut m = load(c, &mid)?;
        supervision::first_read(c, &mut m, &inspector, &lead)?;
        save(c, &mut m)?;
        assert_eq!(messages(&public(c, &m)?, "supervision.merged").len(), 1);
        bail!("read interrupted before tool transaction committed")
    });
    assert!(aborted.is_err());
    assert_eq!(status(&mid)?, before);
    progress(&lead, "发现异常，正在复核")?;
    assert_eq!(
        context(&inspector)?["supervision"]["observations"]["progress"],
        "发现异常，正在复核"
    );
    assert_eq!(messages(&status(&mid)?, "supervision.merged").len(), 1);
    complete(inspector.clone())?; // no receipt, even though a merge was logged
    let blocked = status(&mid)?;
    assert_eq!(blocked["phase"], "blocked");
    assert_eq!(blocked["supervision"]["canRetry"], true);
    decide(&mid, "retry-supervision", json!({"confirm":true}))?;
    let retry = claim("inspector")?;
    assert_ne!(retry.id, inspector.id);
    assert!(context(&inspector).is_err());
    progress(&lead, "复核已完成")?;
    let next = context(&retry)?;
    assert_eq!(
        next["supervision"]["observations"]["progress"],
        "复核已完成"
    );
    assert_eq!(
        next["supervision"]["previousObservations"]["progress"],
        "发现异常，正在复核"
    );
    receipt(&retry, false)?;
    complete(retry)?;
    assert_eq!(messages(&status(&mid)?, "supervision.merged").len(), 2);
    Ok(())
}

#[test]
fn no_refresh_after_pause_receipt_or_unchanged_first_read_or_for_old_records() -> Result<()> {
    for boundary in ["pause", "receipt", "read", "old"] {
        let mid = setup(json!({"structure":"small"}))?;
        let inspector = claim("inspector")?;
        let lead = claim("lead")?;
        match boundary {
            "pause" => {
                decide(&mid, "pause", json!({}))?;
                assert!(
                    status(&mid)?["supervision"]
                        .get("inspectionProgress")
                        .is_none()
                );
                assert!(context(&inspector).is_err());
                decide(&mid, "resume", json!({}))?;
            }
            "receipt" => {
                receipt(&inspector, false)?;
            }
            "read" => {
                context(&inspector)?;
            }
            _ => {
                // Simulate deserializing an inspection launched by an older binary.
                store::tx(|c| {
                    let mut value = serde_json::to_value(load(c, &mid)?)?;
                    let s = value["supervision"].as_object_mut().unwrap();
                    assert!(s.remove("input").is_some());
                    assert!(s.remove("inspection_counts").is_some());
                    save(c, &mut serde_json::from_value(value)?)
                })?;
            }
        }
        progress(&lead, "待补验第二个入口")?;
        let pending = status(&mid)?;
        let progress = &pending["supervision"]["inspectionProgress"];
        assert!(!text(progress, "summary").contains("待一并核查"));
        if boundary == "old" {
            assert_eq!(progress["state"], "checking");
            assert!(progress["readAt"].is_null());
        }
        assert_eq!(
            context(&inspector)?["supervision"]["observations"]["progress"],
            "",
            "{boundary}"
        );
        if boundary != "receipt" {
            receipt(&inspector, false)?;
        }
        complete(inspector)?;
        check(false)?;
        let state = status(&mid)?;
        assert!(
            messages(&state, "supervision.merged").is_empty(),
            "{boundary}"
        );
        assert_eq!(
            messages(&state, "supervision.superseded").len(),
            1,
            "{boundary}"
        );
        assert_eq!(state["supervision"]["stage"], "working");
        let counts = &state["supervision"]["inspectionCounts"];
        assert_eq!(counts["partial"], boundary == "old");
        assert_eq!(counts["scheduled"], if boundary == "old" { 1 } else { 2 });
        assert_eq!(counts["merged"], 0);
        assert_eq!(counts["superseded"], 1);
        let old = messages(&state, "supervision.superseded")[0];
        assert_eq!(
            old["report"]["readAt"].is_number(),
            matches!(boundary, "pause" | "read")
        );
    }
    Ok(())
}

#[test]
fn counts_survive_the_history_limit_and_the_next_inspector_stays_independent() -> Result<()> {
    let mid = setup(json!({"structure":"small"}))?;
    let first = claim("inspector")?;
    let lead = claim("lead")?;
    progress(&lead, "初步核查")?;
    context(&first)?;
    receipt(&first, false)?;
    complete(first)?;
    store::tx(|c| {
        let m = load(c, &mid)?;
        for i in 0..101 {
            log(
                c,
                &m,
                "message",
                json!({"from":"operator","text":i.to_string()}),
            )?;
        }
        Ok(())
    })?;
    progress(&lead, "补验进行中")?;
    tick()?;
    let next = claim("inspector")?;
    assert!(
        !context(&next)?["supervision"]
            .to_string()
            .contains("初步核查")
    );
    receipt(&next, false)?;
    complete(next)?;
    let state = status(&mid)?;
    assert!(messages(&state, "supervision.merged").is_empty());
    assert_eq!(state["history"].as_array().unwrap().len(), 100);
    assert_eq!(
        state["supervision"]["inspectionCounts"],
        json!({"scheduled":2,"merged":1,"superseded":0,"partial":false})
    );
    assert_eq!(
        state["supervision"]["inspectionSummary"],
        "安排监察 2 轮，首读合并 1 轮，进度变化重查 0 轮"
    );
    Ok(())
}

#[test]
fn merged_risk_still_requires_response_before_checking_followup_progress() -> Result<()> {
    let mid = setup(json!({"structure":"small"}))?;
    let inspector = claim("inspector")?;
    let lead = claim("lead")?;
    progress(&lead, "只核验了甲")?;
    assert_eq!(
        context(&inspector)?["supervision"]["observations"]["progress"],
        "只核验了甲"
    );
    receipt(&inspector, true)?;
    complete(inspector)?;
    progress(&lead, "已补验乙")?;
    tick()?;
    let view = status(&mid)?;
    let finding = &view["supervision"]["finding"];
    assert_eq!(finding["status"], "risk");
    assert!(view["supervision"]["response"].is_null());
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    agent::tool(
        &lead,
        "forge_response",
        &id(),
        &json!({
            "findingId":finding["id"],"decision":"采纳","nextAction":"复测乙"
        }),
    )?;
    tick()?;
    let follow = claim("inspector")?;
    assert_eq!(
        context(&follow)?["supervision"]["observations"]["progress"],
        "已补验乙"
    );
    receipt(&follow, false)?;
    complete(follow)?;
    assert_eq!(messages(&status(&mid)?, "supervision.response").len(), 1);
    Ok(())
}

#[test]
fn racing_reads_and_progress_commit_one_snapshot_and_never_lose_the_last_change() -> Result<()> {
    let mid = setup(json!({"structure":"small"}))?;
    let inspector = claim("inspector")?;
    let lead = claim("lead")?;
    progress(&lead, "已核验甲")?;
    let path = root();
    let barrier = std::sync::Barrier::new(3);
    let ready = || {
        TEST_ROOT.set(Some(path.clone()));
        barrier.wait();
    };
    let (a, b, write) = std::thread::scope(|threads| {
        let read = || {
            ready();
            context(&inspector)
        };
        let a = threads.spawn(read);
        let b = threads.spawn(read);
        let update = threads.spawn(|| {
            ready();
            progress(&lead, "已核验甲乙")
        });
        (a.join().unwrap(), b.join().unwrap(), update.join().unwrap())
    });
    write?;
    let snapshot = a?["supervision"].clone();
    assert_eq!(snapshot, b?["supervision"]);
    let seen = text(&snapshot["observations"], "progress");
    assert!(matches!(seen, "已核验甲" | "已核验甲乙"));
    let stale = seen == "已核验甲";
    receipt(&inspector, false)?;
    complete(inspector)?;
    tick()?;
    if stale {
        check(false)?;
    }
    let current = status(&mid)?;
    assert_eq!(current["supervision"]["stage"], "working");
    assert_eq!(messages(&current, "supervision.merged").len(), 1);
    assert_eq!(
        messages(&current, "supervision.superseded").len(),
        usize::from(stale)
    );
    assert_eq!(
        context(&lead)?["supervision"]["observations"]["progress"],
        "已核验甲乙"
    );
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    Ok(())
}
