//! Real sealed files, decisions and role handoff. All models are simulated.
use super::first_change::context;
use super::*;

fn candidate(structure: &str, budget: u64) -> Result<(String, Work, Work)> {
    let mut opts = json!({"mode":"copy","maxFixes":budget,"changeScope":{"files":[
        "result.txt", "src/policy.rs","src/agent.rs"
    ]}});
    if !structure.is_empty() {
        opts["structure"] = json!(structure);
    }
    let mid = setup_with_options(opts)?;
    if structure == "small" {
        check(false)?;
    } else if structure == "full" {
        plan("planning", "核查原用法")?;
        check(true)?;
        plan("dispatching", "核查两种用法")?;
    }
    let lead = claim("lead")?;
    let dir = PathBuf::from(&lead.path).join("src");
    fs::create_dir(&dir)?;
    fs::write(
        dir.join("policy.rs"),
        concat!(
            "enum Output { Visible, Hidden }\n",
            "fn plan() {\n    observe(Output::Visible);\n}\n",
            "fn message() {\n    route(Output::Visible);\n}\n",
            "// Output::Visible PRIVATE_COMMENT\n",
            "const EXAMPLE: &str = \"Output::Visible PRIVATE_STRING\";\n",
        ),
    )?;
    fs::write(
        dir.join("agent.rs"),
        "fn receive() {\n    policy::message();\n}\n",
    )?;
    finish_lead(lead.clone())?;
    Ok((mid, lead, claim("review")?))
}

#[test]
fn repair_surfaces_an_unmentioned_caller_without_leaking_code_to_the_next_review() -> Result<()> {
    for structure in ["small", "full"] {
        let (mid, lead, reviewer) = candidate(structure, 1)?;
        let first = status(&mid)?;
        let checks = report(
            reviewer.clone(),
            "fail",
            "隐藏内容仍算进度",
            "src/policy.rs:3",
        )?;
        let pending = status(&mid)?;
        assert_eq!(pending["supervision"]["repairPending"], true);
        let inspector = claim("inspector")?;
        let input = context(&inspector)?;
        let feedback = &input["reviewFeedback"];
        assert_eq!(feedback["checks"], checks);
        let related = &feedback["relatedChecks"];
        assert!(related.is_object(), "missing related source locations");
        assert_eq!(related["seq"], first["candidate"]["seq"]);
        assert_eq!(related["digest"], first["candidate"]["digest"]);
        assert_eq!(related["reviewer"], reviewer.id);
        let locations = related["locations"].as_array().unwrap();
        assert_eq!(locations.len(), 1, "{locations:?}");
        let item = &locations[0];
        assert_eq!(item["from"], json!({"file":"src/policy.rs","line":3}));
        assert_eq!(item["target"], json!({"file":"src/policy.rs","line":6}));
        assert_eq!(item["caller"], json!({"file":"src/agent.rs","line":2}));
        assert!(!related.to_string().contains("PRIVATE_"));
        assert!(!related.to_string().contains("Output::Visible"));
        assert!(!related.to_string().contains(&lead.path));
        assert_eq!(pending["supervision"]["relatedChecks"], *related);
        let line = pending["supervision"]["relatedLines"][0].as_str().unwrap();
        assert!(line.contains("src/policy.rs:3") && line.contains("src/agent.rs:2"));
        assert_eq!(context(&inspector)?["reviewFeedback"], *feedback);
        assert!(engine::next_on(&mut store::db()?)?.is_none());
        receipt(&inspector, false)?;
        complete(inspector)?;
        let next = claim("lead")?;
        assert_eq!(next.id, lead.id);
        assert_eq!(context(&next)?["reviewFeedback"], *feedback);
        assert!(next.prompt.contains("relatedChecks"));
        assert_eq!(status(&mid)?["fixes"], 1);
        finish_lead(next)?;
        let review = claim("review")?;
        let clean = context(&review)?;
        assert!(clean.get("reviewFeedback").is_none());
        assert!(!clean.to_string().contains("relatedChecks"));
        assert_ne!(review.id, reviewer.id);
        report(review, "pass", "实际两种输入均已验证", "result.txt")?;
        let end = status(&mid)?;
        assert_eq!(end["phase"], "delivered");
        assert!(end["supervision"].get("relatedChecks").is_none());
        assert_eq!(end["questions"], 0);
    }
    Ok(())
}

#[test]
fn similar_feedback_from_another_candidate_cannot_supply_repair_hints() -> Result<()> {
    let (mid, _, review) = candidate("small", 0)?;
    report(review, "fail", "缺陷", "src/policy.rs:3")?;
    let c = store::db()?;
    let m = load(&c, &mid)?;
    let current = store::load(&c, &m.lead)?;
    let feedback = json!({"rev":current.rev+1,"seq":current.candidate_seq,
        "work":m.reviewer,"checks":m.verdict});
    let mut original = feedback.clone();
    super::super::super::related::attach(&c, &m, &current, &mut original)?;
    assert!(original["relatedChecks"].is_object());
    for changed in ["digest", "seq", "verdict", "reviewer", "basis"] {
        let mut w = current.clone();
        let mut other = m.clone();
        match changed {
            "digest" => w.digest = hash("another"),
            "seq" => w.candidate_seq += 1,
            "verdict" => other.verdict[0]["actual"] = json!("另一处问题"),
            "reviewer" => other.reviewer = id(),
            _ => other.basis = id(),
        }
        let mut next = json!({"rev":w.rev+1,"seq":w.candidate_seq,"work":other.reviewer,"checks":other.verdict});
        super::super::super::related::attach(&c, &other, &w, &mut next)?;
        assert!(next.get("relatedChecks").is_none(), "{changed}");
    }
    Ok(())
}

#[test]
fn extension_keeps_the_bound_locations_for_all_three_roles_after_the_mail_rolls_over() -> Result<()>
{
    let (mid, _, reviewer) = candidate("full", 0)?;
    report(reviewer, "fail", "隐藏内容仍算进度", "policy.rs:3")?;
    let state = status(&mid)?;
    assert_eq!(state["phase"], "blocked");
    assert!(state["supervision"].get("relatedChecks").is_none());
    store::tx(|c| {
        let m = load(c, &mid)?;
        for _ in 0..101 {
            log(
                c,
                &m,
                "message",
                json!({"from":"operator","text":"补充记录"}),
            )?;
        }
        Ok(())
    })?;
    let request = extend(&status(&mid)?, 1);
    let accepted = execute(&request)?;
    assert_eq!(execute(&request)?, accepted);
    let inspector = claim("inspector")?;
    let ctx = context(&inspector)?;
    let locations = &ctx["reviewFeedback"]["relatedChecks"];
    assert_eq!(locations["seq"], state["candidate"]["seq"]);
    assert_eq!(locations["locations"][0]["caller"]["line"], 2);
    receipt(&inspector, true)?;
    complete(inspector)?;
    let controller = claim("controller")?;
    let decision = context(&controller)?;
    assert_eq!(decision["reviewFeedback"]["relatedChecks"], *locations);
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    agent::tool(
        &controller,
        "forge_direction",
        &id(),
        &json!({
            "plan":"对两处输入做相同核对","verification":"保留原可见用法","reason":"核实同一状态"
        }),
    )?;
    complete(controller)?;
    let next = claim("lead")?;
    assert_eq!(
        context(&next)?["reviewFeedback"]["relatedChecks"],
        *locations
    );
    assert_eq!(status(&mid)?["fixes"], 1);
    Ok(())
}

#[test]
fn absent_unsafe_or_outdated_hints_never_block_or_expand_a_repair() -> Result<()> {
    for (structure, evidence) in [
        ("", "policy.rs:3"),
        ("small", "../src/policy.rs:3"),
        ("small", "src/policy.rs:0"),
        ("small", "src/policy.rs:8–9"),
        ("small", "src/policy.rs:5000"),
        ("small", "尚未给出可定位的证据"),
    ] {
        let (mid, _, review) = candidate(structure, 1)?;
        report(review, "fail", "缺少核对", evidence)?;
        if !structure.is_empty() {
            let inspector = claim("inspector")?;
            let ctx = context(&inspector)?;
            assert!(
                ctx["reviewFeedback"].get("relatedChecks").is_none(),
                "{evidence}"
            );
            receipt(&inspector, false)?;
            complete(inspector)?;
        }
        let lead = claim("lead")?;
        assert!(!lead.prompt.contains("relatedChecks"));
        assert!(
            context(&lead)?["reviewFeedback"]
                .get("relatedChecks")
                .is_none()
        );
        assert_eq!(status(&mid)?["fixes"], 1);
    }
    Ok(())
}
