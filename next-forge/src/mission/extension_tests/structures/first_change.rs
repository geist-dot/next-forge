//! Feed app-server notifications to the driver with its original Work snapshot.
//! Only the model turns and asynchronous delivery writer are simulated.
use super::*;

pub(super) fn send(w: &Work, method: &str, mut params: Value) -> Result<()> {
    if params.get("threadId").is_none() {
        params["threadId"] = json!(w.thread);
    }
    if params.get("turnId").is_none() {
        params["turnId"] = json!(w.turn);
    }
    let mut pipe = delivery_stream::Pipe::new();
    let event = json!({"method":method,"params":params});
    assert!(driver::observe(&mut pipe, now(), &mut w.clone(), &event)?.is_none());
    pipe.drain()
}

pub(super) fn change(path: &str) -> Value {
    json!({"item":{"id":id(),"type":"fileChange","status":"completed",
        "changes":[{"path":path,"kind":{"type":"update"},"diff":"PATCH_SENTINEL"}]}})
}

pub(super) fn context(w: &Work) -> Result<Value> {
    agent::tool(w, "forge_mission_context", &id(), &json!({}))
}

fn idle(lead: &Work) -> Result<()> {
    tick()?;
    assert_eq!(status(&lead.mission)?["supervision"]["stage"], "working");
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    Ok(())
}

fn checking(lead: &Work, name: &str) -> Result<(Work, Value)> {
    tick()?;
    let view = status(&lead.mission)?;
    assert_eq!(view["lead"]["status"], "running");
    assert_eq!(view["supervision"]["stage"], "checking");
    let inspector = claim("inspector")?;
    assert_eq!(view["inspector"]["id"], inspector.id);
    let ctx = context(&inspector)?;
    assert_eq!(ctx["mission"], lead.mission);
    assert_eq!(ctx["supervision"]["stage"], "checking");
    assert!(!ctx.to_string().contains("PATCH_SENTINEL"));
    let obs = &ctx["supervision"]["observations"];
    assert_eq!(obs["lead"], lead.id);
    assert_eq!(obs["rev"], lead.rev);
    assert_eq!(obs["firstFileChange"]["files"][0], name);
    assert_eq!(context(lead)?["supervision"]["observations"], *obs);
    Ok((inspector, obs.clone()))
}

#[test]
fn silent_first_change_reaches_inspector_while_small_or_full_lead_runs() -> Result<()> {
    for structure in ["small", "full"] {
        let mid = setup(json!({"structure":structure,"mode":"copy"}))?;
        if structure == "full" {
            plan("planning", "核验甲")?;
            check(true)?;
            plan("dispatching", "核验甲乙")?;
        } else {
            check(false)?;
        }
        let lead = claim("lead")?;
        assert_eq!(status(&mid)?["supervision"]["stage"], "working");
        assert!(engine::next_on(&mut store::db()?)?.is_none());
        send(&lead, "item/completed", change("result.txt"))?;
        let (inspector, obs) = checking(&lead, "result.txt")?;
        assert_eq!(obs["firstFileChange"]["count"], 1);
        for key in ["plan", "progress", "publicMessage"] {
            assert_eq!(obs[key], "");
        }
        receipt(&inspector, false)?;
        complete(inspector)?;
        finish_lead(lead)?;
        let review = claim("review")?;
        let ctx = context(&review)?;
        assert!(ctx.get("supervision").is_none());
        assert!(!ctx.to_string().contains("firstFileChange"));
        report(review, "pass", "两个入口", "result.txt")?;
        assert_eq!(status(&mid)?["phase"], "delivered");
    }
    Ok(())
}

#[test]
fn busy_inspector_catches_up_once_without_forwarding_a_large_patch() -> Result<()> {
    let mid = setup(json!({"structure":"small"}))?;
    let busy = claim("inspector")?;
    let lead = claim("lead")?;
    let frozen = context(&busy)?["supervision"]["observations"].clone();
    assert!(frozen.get("firstFileChange").is_none());
    receipt(&busy, true)?;

    let mut first = change("unused");
    let mut entries = vec![];
    for path in [
        r"C:\PRIVATE_DIR\first.rs",
        "PRIVATE_DIR/sk-abcdefghijklmnop.txt",
        &format!("甲\n{}", "乙".repeat(120)),
        "omitted1",
        "omitted2",
        "omitted3",
    ] {
        entries.push(json!({"path":path,"kind":{"type":"update"},
            "diff":format!("PATCH_SENTINEL{}", "x".repeat(70_000))}));
    }
    first["item"]["changes"] = json!(entries);
    send(&lead, "item/completed", first.clone())?;
    let body: String = store::db()?.query_row(
        "SELECT body FROM events WHERE work=? AND kind='item/completed' ORDER BY seq DESC LIMIT 1",
        [&lead.id],
        |row| row.get(0),
    )?;
    let event: Value = serde_json::from_str(&body)?;
    assert_eq!(event["payload"]["truncated"], true);
    assert!(text(&event["payload"], "excerpt").contains("PATCH_SENTINEL"));
    for item in [first, change("second.rs"), change("third.rs")] {
        send(&lead, "item/completed", item)?;
        tick()?;
        assert!(engine::next_on(&mut store::db()?)?.is_none());
        assert_eq!(context(&busy)?["supervision"]["observations"], frozen);
    }
    complete(busy)?;
    let (inspector, obs) = checking(&lead, "first.rs")?;
    assert_eq!(inspector.rev, 2);
    assert!(status(&mid)?["supervision"]["notice"].is_null());
    let clue = &obs["firstFileChange"];
    assert_eq!(clue["count"], 6);
    assert_eq!(clue["files"].as_array().unwrap().len(), 3);
    assert_eq!(clue["files"][1], "[已隐藏].txt");
    assert_eq!(clue["files"][2], format!("甲_{}", "乙".repeat(62)));
    assert!(clue.to_string().len() < 1024);
    for forbidden in [
        "PRIVATE_DIR",
        "omitted",
        "excerpt",
        "diff",
        "payload",
        "sk-",
    ] {
        assert!(!obs.to_string().contains(forbidden));
    }
    receipt(&inspector, false)?;
    complete(inspector)?;
    send(&lead, "item/completed", change("fourth.rs"))?;
    idle(&lead)?;
    assert_eq!(context(&lead)?["supervision"]["observations"], obs);

    agent::tool(
        &lead,
        "forge_message",
        &id(),
        &json!({"text":"已验证甲乙","needsAnswer":false}),
    )?;
    let (later, next) = checking(&lead, "first.rs")?;
    assert_eq!(later.rev, 3);
    assert_eq!(next["progress"], "已验证甲乙");
    assert_eq!(next["firstFileChange"], *clue);
    receipt(&later, false)?;
    complete(later)?;
    idle(&lead)
}

#[test]
fn prior_public_content_suppresses_only_the_extra_file_check() -> Result<()> {
    for source in ["tool", "steps", "plan", "message", "reply"] {
        setup(json!({"structure":"small"}))?;
        check(false)?;
        let lead = claim("lead")?;
        let field = match source {
            "tool" => {
                let published = driver::dynamic(
                    &lead,
                    &store::db()?,
                    &json!({
                        "tool":"forge_publish_plan","callId":id(),"threadId":lead.thread,"turnId":lead.turn,
                        "arguments":{"plan":r#"{"目标":"验证甲乙"}"#}
                    }),
                )?;
                assert_eq!(published["success"], true);
                "plan"
            }
            "steps" => {
                send(
                    &lead,
                    "turn/plan/updated",
                    json!({"plan":[{"step":"验证甲乙","status":"inProgress"}]}),
                )?;
                "plan"
            }
            "plan" => {
                send(
                    &lead,
                    "item/completed",
                    json!({"item":{"id":id(),"type":"plan","text":"验证甲乙"}}),
                )?;
                "plan"
            }
            "message" => {
                agent::tool(
                    &lead,
                    "forge_message",
                    &id(),
                    &json!({"text":"验证甲乙","needsAnswer":false}),
                )?;
                "progress"
            }
            _ => {
                send(
                    &lead,
                    "item/completed",
                    json!({"item":{"id":id(),"type":"agentMessage","text":"验证甲乙"}}),
                )?;
                "publicMessage"
            }
        };
        tick()?;
        let prior = claim("inspector")?;
        let obs = context(&prior)?["supervision"]["observations"].clone();
        assert!(text(&obs, field).contains("验证甲乙"));
        assert!(obs.get("firstFileChange").is_none());
        receipt(&prior, false)?;
        complete(prior)?;
        if source == "steps" {
            // Replacing an inspected plan with an empty update doesn't erase
            // the fact that this lead already made progress public this rev.
            send(&lead, "turn/plan/updated", json!({"plan":[]}))?;
            tick()?;
            check(false)?;
        }
        idle(&lead)?;
        assert!(lead.plan.is_empty() && lead.reply.is_empty());
        send(&lead, "item/completed", change("after.rs"))?;
        idle(&lead)?;
        assert!(
            context(&lead)?["supervision"]["observations"]
                .get("firstFileChange")
                .is_none()
        );
    }
    Ok(())
}

#[test]
fn blank_metadata_hidden_and_help_are_not_prior_progress() -> Result<()> {
    for (method, params) in [
        ("turn/plan/updated", json!({"plan":[]})),
        (
            "turn/plan/updated",
            json!({"explanation":"  ","plan":[{"status":"inProgress","step":" \t"}]}),
        ),
        ("item/completed", json!({"item":{"type":"plan","id":id()}})),
        (
            "item/completed",
            json!({"item":{"type":"plan","id":id(),"text":" \n "}}),
        ),
        (
            "item/completed",
            json!({"item":{"type":"agentMessage","id":id(),"text":"  "}}),
        ),
    ] {
        setup(json!({"structure":"small"}))?;
        check(false)?;
        let lead = claim("lead")?;
        send(&lead, method, params)?;
        // Consume the old mechanism's check of the changed Work field first.
        tick()?;
        check(false)?;
        for mode in ["hide", "block"] {
            send(
                &lead,
                "item/completed",
                json!({"item":{"type":"agentMessage","id":id(),
                "display":{"mode":mode},"text":"不可见"}}),
            )?;
        }
        agent::tool(
            &lead,
            "forge_message",
            &id(),
            &json!({"text":"确认入口？","needsAnswer":true}),
        )?;
        idle(&lead)?;
        send(&lead, "item/completed", change("visible.rs"))?;
        let (inspector, obs) = checking(&lead, "visible.rs")?;
        assert!(!obs.to_string().contains("不可见"));
        assert_eq!(obs["progress"], "");
        receipt(&inspector, false)?;
        complete(inspector)?;
    }
    Ok(())
}

fn plan_lead(structure: &str) -> Result<Work> {
    setup(json!({"structure":structure}))?;
    if structure == "full" {
        plan("planning", "核验甲")?;
        check(true)?;
        plan("dispatching", "核验甲乙")?;
    } else {
        check(false)?;
    }
    claim("lead")
}

fn inspect_masked_plan(lead: &Work, params: Value, visible: bool) -> Result<String> {
    let method = if params["item"].is_object() {
        "item/completed"
    } else {
        "turn/plan/updated"
    };
    send(lead, method, params)?;
    settle_masked(lead, "plan", visible)
}

// Settle the original public update before sending a file. Counting checks
// in a single tick would not distinguish a progress check from a file check.
fn settle_masked(lead: &Work, field: &str, visible: bool) -> Result<String> {
    tick()?;
    let inspector = claim("inspector")?;
    let ctx = context(&inspector)?;
    assert_eq!(ctx["mission"], lead.mission);
    assert_eq!(ctx["supervision"]["stage"], "checking");
    assert!(!ctx.to_string().contains("demo"));
    let obs = &ctx["supervision"]["observations"];
    assert!(obs.get("firstFileChange").is_none());
    let shown = text(obs, field);
    assert!(shown.contains("[已隐藏]"));
    assert_eq!(shown.contains("核对配置"), visible);
    receipt(&inspector, false)?;
    complete(inspector)?;
    idle(lead)?;
    Ok(shown.to_owned())
}

fn expect_first_only(lead: &Work, field: &str, shown: &str) -> Result<()> {
    send(lead, "item/completed", change("first.rs"))?;
    let (inspector, obs) = checking(lead, "first.rs")?;
    assert_eq!(obs[field], shown);
    receipt(&inspector, false)?;
    complete(inspector)?;
    send(lead, "item/completed", change("second.rs"))?;
    idle(lead)?;
    assert_eq!(context(lead)?["supervision"]["observations"], obs);
    Ok(())
}

#[test]
fn fully_redacted_plans_leave_the_first_change_available() -> Result<()> {
    for structure in ["small", "full"] {
        for params in [
            json!({"plan":[{"step":"API_KEY=demo","status":"inProgress"}]}),
            json!({"plan":[],"explanation":"PASSWORD=demo"}),
            json!({"item":{"id":id(),"type":"plan","text":"PASSWORD=demo"}}),
            json!({"item":{"id":id(),"type":"plan","text":"API_KEY=demo \n PASSWORD=demo"}}),
        ] {
            let lead = plan_lead(structure)?;
            let shown = inspect_masked_plan(&lead, params, false)?;
            expect_first_only(&lead, "plan", &shown)?;
        }
    }
    Ok(())
}

#[test]
fn visible_plan_content_survives_redaction_and_later_hidden_updates() -> Result<()> {
    for structure in ["small", "full"] {
        for (params, replace) in [
            (
                json!({"plan":[{"step":"核对配置 API_KEY=demo","status":"pending"}]}),
                false,
            ),
            (
                json!({"plan":[{"step":"API_KEY=demo","status":"pending"}],"explanation":"核对配置"}),
                false,
            ),
            (
                json!({"item":{"id":id(),"type":"plan","text":"核对配置 PASSWORD=demo"}}),
                false,
            ),
            (
                // A visible explanation must still count when the generic
                // event-size limit later wraps the plan in an excerpt.
                json!({"explanation":"核对配置 PASSWORD=demo",
                    "plan":vec![json!({"step":"x".repeat(62_000),"status":"pending"});5]}),
                false,
            ),
            (
                json!({"plan":[{"step":"核对配置","status":"pending"}],"explanation":"PASSWORD=demo"}),
                true,
            ),
        ] {
            let lead = plan_lead(structure)?;
            inspect_masked_plan(&lead, params, true)?;
            if replace {
                inspect_masked_plan(
                    &lead,
                    json!({"plan":[],"explanation":"PASSWORD=demo"}),
                    false,
                )?;
            }
            send(&lead, "item/completed", change("after.rs"))?;
            idle(&lead)?;
            assert!(
                context(&lead)?["supervision"]["observations"]
                    .get("firstFileChange")
                    .is_none()
            );
        }
    }
    Ok(())
}

// Exercise the same public fields with and without visible text. Messages
// carry literal markers; other cases get their markers from the real scrubber.
const MASK_CASES: [(&str, &str); 6] = [
    ("step", "API_KEY=demo, PASSWORD=demo"),
    ("explanation", r#"「PASSWORD="demo"」、（API_KEY="demo"）"#),
    ("plan", "PASSWORD='demo' | API_KEY=demo"),
    ("tool", r#"PASSWORD="demo""#),
    ("reply", r#"PASSWORD="demo""#),
    ("message", "「[已隐藏]」、（[已隐藏]）"),
];

fn publish_mask_case(lead: &Work, source: &str, input: &str) -> Result<&'static str> {
    match source {
        "message" => {
            let result = agent::tool(
                lead,
                "forge_message",
                &id(),
                &json!({"text":input,"needsAnswer":false}),
            )?;
            assert_eq!(result["recorded"], true);
            return Ok("progress");
        }
        "tool" => {
            let result = driver::dynamic(
                lead,
                &store::db()?,
                &json!({"tool":"forge_publish_plan","callId":id(),"threadId":lead.thread,
                    "turnId":lead.turn,"arguments":{"plan":input}}),
            )?;
            assert_eq!(result["success"], true);
        }
        "step" => send(
            lead,
            "turn/plan/updated",
            json!({"plan":[{"step":input,"status":"inProgress"}]}),
        )?,
        "explanation" => send(
            lead,
            "turn/plan/updated",
            json!({"plan":[],"explanation":input}),
        )?,
        "plan" | "reply" => {
            let ty = if source == "reply" {
                "agentMessage"
            } else {
                "plan"
            };
            send(
                lead,
                "item/completed",
                json!({"item":{"type":ty,"id":id(),"text":input}}),
            )?;
            if source == "reply" {
                return Ok("publicMessage");
            }
        }
        _ => unreachable!(),
    }
    Ok("plan")
}

#[test]
fn placeholder_signal_is_inspected_without_consuming_the_first_change() -> Result<()> {
    for structure in ["small", "full"] {
        let lead = plan_lead(structure)?;
        publish_mask_case(&lead, "message", "[已隐藏]")?;
        assert_eq!(settle_masked(&lead, "progress", false)?, "[已隐藏]");
        expect_first_only(&lead, "progress", "[已隐藏]")?;

        // A later real message still gets checked with the original clue.
        publish_mask_case(&lead, "message", "核对配置")?;
        let (inspector, obs) = checking(&lead, "first.rs")?;
        assert_eq!(obs["progress"], "核对配置");
        receipt(&inspector, false)?;
        complete(inspector)?;
        idle(&lead)?;
    }
    Ok(())
}

#[test]
fn mask_separators_and_quotes_still_allow_one_file_check() -> Result<()> {
    for structure in ["small", "full"] {
        for (source, input) in MASK_CASES {
            let lead = plan_lead(structure)?;
            let field = publish_mask_case(&lead, source, input)?;
            let shown = settle_masked(&lead, field, false)?;
            match source {
                "message" => assert_eq!(shown, input),
                "step" => assert!(shown.contains("[已隐藏], [已隐藏]")),
                "tool" | "reply" => assert_eq!(shown, "[已隐藏]\""),
                _ => {}
            }
            // The persisted signal/plan/reply is still present on the
            // no-marker read path. It must not be promoted on the first file.
            expect_first_only(&lead, field, &shown)?;
        }
        // scrub clips before masking: the public suffix still contains
        // letters and digits, but only describes the original size.
        let lead = plan_lead(structure)?;
        let value = format!("PASSWORD={}", "x".repeat(70_000));
        publish_mask_case(&lead, "reply", &value)?;
        let shown = settle_masked(&lead, "publicMessage", false)?;
        assert!(shown.contains("[截断，共 70009 字节]"));
        expect_first_only(&lead, "publicMessage", &shown)?;
    }
    Ok(())
}

#[test]
fn visible_progress_survives_mask_residue_and_later_placeholder_messages() -> Result<()> {
    for structure in ["small", "full"] {
        for (source, input) in MASK_CASES {
            let lead = plan_lead(structure)?;
            let field = publish_mask_case(&lead, source, &format!("核对配置 {input}"))?;
            settle_masked(&lead, field, true)?;
            // In particular, overwrite a useful signal with a placeholder:
            // the first useful activity must outlive the latest snapshot.
            publish_mask_case(&lead, "message", "[已隐藏]")?;
            assert_eq!(settle_masked(&lead, "progress", false)?, "[已隐藏]");
            send(&lead, "item/completed", change("after.rs"))?;
            idle(&lead)?;
            assert!(
                context(&lead)?["supervision"]["observations"]
                    .get("firstFileChange")
                    .is_none()
            );
        }
    }
    Ok(())
}

#[test]
fn only_confirmed_changes_of_this_running_lead_consume_the_opportunity() -> Result<()> {
    let mid = setup(json!({"structure":"small"}))?;
    let busy = claim("inspector")?;
    let lead = claim("lead")?;
    send(&busy, "item/completed", change("inspector.rs"))?;
    let impostor = Work {
        duty: "lead".into(),
        ..busy.clone()
    };
    send(&impostor, "item/completed", change("impostor.rs"))?;
    receipt(&busy, false)?;
    complete(busy)?;
    idle(&lead)?;
    let bad = change("wrong.rs");
    for method in [
        "item/started",
        "item/fileChange/patchUpdated",
        "item/fileChange/outputDelta",
        "turn/diff/updated",
        "files.activity",
    ] {
        send(&lead, method, bad.clone())?;
    }
    for status in [
        "failed",
        "declined",
        "rejected",
        "inProgress",
        "unknown",
        "",
    ] {
        let mut params = bad.clone();
        params["item"]["status"] = json!(status);
        send(&lead, "item/completed", params)?;
    }
    let mut absent = bad.clone();
    absent["item"].as_object_mut().unwrap().remove("status");
    send(&lead, "item/completed", absent)?;
    for changes in [
        Value::Null,
        json!([]),
        json!([null,{},{"path":" \t"},{"path":"dir/"}]),
    ] {
        let mut params = bad.clone();
        params["item"]["changes"] = changes;
        send(&lead, "item/completed", params)?;
    }
    let mut command = bad.clone();
    command["item"]["type"] = json!("commandExecution");
    send(&lead, "item/completed", command)?;
    for (key, value) in [
        ("threadId", json!(id())),
        ("turnId", json!(id())),
        ("turnId", json!("")),
        ("turnId", Value::Null),
    ] {
        let mut params = bad.clone();
        params[key] = value;
        send(&lead, "item/completed", params)?;
    }
    // Now let the frame match an obsolete driver, but not the current Work.
    for stale in [
        Work {
            instance: id(),
            ..lead.clone()
        },
        Work {
            thread: id(),
            ..lead.clone()
        },
        Work {
            turn: id(),
            ..lead.clone()
        },
        Work {
            rev: lead.rev + 1,
            ..lead.clone()
        },
        Work {
            status: "stopping".into(),
            ..lead.clone()
        },
    ] {
        send(&stale, "item/completed", bad.clone())?;
    }
    decide(&mid, "pause", json!({}))?;
    send(&lead, "item/completed", change("paused.rs"))?;
    decide(&mid, "resume", json!({}))?;
    idle(&lead)?;
    send(&lead, "item/completed", change("real.rs"))?;
    let (inspector, _) = checking(&lead, "real.rs")?;
    receipt(&inspector, false)?;
    complete(inspector)?;
    idle(&lead)
}

#[test]
fn concurrent_missions_do_not_share_changes() -> Result<()> {
    setup(json!({"structure":"small"}))?;
    check(false)?;
    let one = claim("lead")?;
    // Unlike another setup(), create this one in the very same store.
    execute(&json!({"cmd":"mission_new","op":id(),"mode":"lab","structure":"small"}))?;
    check(false)?;
    let other = claim("lead")?;
    assert_ne!(one.mission, other.mission);
    let crossed = Work {
        mission: other.mission.clone(),
        ..one.clone()
    };
    send(&crossed, "item/completed", change("crossed.rs"))?;
    idle(&one)?;
    idle(&other)?;
    send(&one, "item/completed", change("one.rs"))?;
    let (inspector, _) = checking(&one, "one.rs")?;
    idle(&other)?;
    assert!(
        context(&other)?["supervision"]["observations"]
            .get("firstFileChange")
            .is_none()
    );
    receipt(&inspector, false)?;
    complete(inspector)?;
    send(&other, "item/completed", change("other.rs"))?;
    let (inspector, _) = checking(&other, "other.rs")?;
    receipt(&inspector, false)?;
    complete(inspector)?;
    idle(&one)
}

#[test]
fn unstructured_mission_is_untouched() -> Result<()> {
    let mid = setup(json!({"prompt":"small full"}))?;
    let lead = claim("lead")?;
    let before = load(&store::db()?, &mid)?.serial;
    send(&lead, "item/completed", change("plain.rs"))?;
    tick()?;
    assert_eq!(load(&store::db()?, &mid)?.serial, before);
    assert!(status(&mid)?.get("supervision").is_none());
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    Ok(())
}

#[test]
fn same_rev_retry_keeps_the_clue_and_full_risk_still_needs_a_decision() -> Result<()> {
    let mid = setup(json!({"structure":"full"}))?;
    let controller = plan("planning", "验证甲")?;
    check(true)?;
    plan("dispatching", "验证甲乙")?;
    let lead = claim("lead")?;
    send(&lead, "item/completed", change("first.rs"))?;
    let (failed, original) = checking(&lead, "first.rs")?;
    complete(failed)?; // no receipt
    assert_eq!(status(&mid)?["phase"], "blocked");
    decide(&mid, "retry-supervision", json!({"confirm":true}))?;
    send(&lead, "item/completed", change("after-retry.rs"))?;
    let (retry, obs) = checking(&lead, "first.rs")?;
    assert_eq!(obs, original);
    receipt(&retry, true)?;
    complete(retry)?;
    let state = status(&mid)?;
    assert_eq!(state["supervision"]["stage"], "responding");
    let answer = json!({"findingId":state["supervision"]["finding"]["id"],
        "decision":"采纳","nextAction":"核验乙"});
    assert!(agent::tool(&lead, "forge_response", &id(), &answer).is_err());
    assert_eq!(plan("responding", "补验乙")?, controller);
    assert_eq!(status(&mid)?["supervision"]["notice"]["turn"], lead.turn);
    agent::tool(&lead, "forge_response", &id(), &answer)?;
    idle(&lead)
}

#[test]
fn new_revision_rearms_after_repair_gate_and_pending_risk() -> Result<()> {
    let mid = setup(json!({"mode":"copy","structure":"small"}))?;
    check(false)?;
    let old = claim("lead")?;
    send(&old, "item/completed", change("old.rs"))?;
    let (inspector, _) = checking(&old, "old.rs")?;
    receipt(&inspector, false)?;
    complete(inspector)?;
    finish_lead(old.clone())?;
    report(claim("review")?, "fail", "只验甲", "缺少乙")?;
    let precheck = claim("inspector")?;
    let before = context(&precheck)?;
    assert_eq!(before["supervision"]["repairPending"], true);
    assert_eq!(before["supervision"]["observations"]["rev"], 2);
    assert!(
        before["supervision"]["observations"]
            .get("firstFileChange")
            .is_none()
    );
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    receipt(&precheck, true)?;
    complete(precheck)?;
    let lead = claim("lead")?;
    assert_eq!(lead.thread, old.thread);
    assert_eq!(lead.rev, 2);
    send(&old, "item/completed", change("late.rs"))?;
    send(&lead, "item/completed", change("new.rs"))?;
    idle(&lead)?; // unresolved precheck risk takes precedence
    let finding = status(&mid)?["supervision"]["finding"]["id"].clone();
    agent::tool(
        &lead,
        "forge_response",
        &id(),
        &json!({
            "findingId":finding,"decision":"采纳","nextAction":"验证乙"
        }),
    )?;
    let (inspector, _) = checking(&lead, "new.rs")?;
    receipt(&inspector, false)?;
    complete(inspector)?;
    idle(&lead)
}
