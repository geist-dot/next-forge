//! Exercise the same prepare, break_run and tick boundaries as the engine.
//! Only model turns and managed process output are protocol fixtures.
use super::*;

fn lost_before_dispatch(q: Value) -> Result<(String, Work, PathBuf, Vec<u8>)> {
    let mid = staged(q)?;
    let path = sample(&mid, false)?;
    let w = engine::next_on(&mut store::db()?)?.context("没有独立审查")?;
    assert_eq!(w.duty, "review");
    assert_eq!(w.status, "starting");
    let bytes = fs::read(&path)?;
    fs::remove_file(&path)?;
    let error = workspace::prepare(&w).unwrap_err();
    engine::break_run(&w, &format!("{error:#}"))?;
    let failed = store::load(&store::db()?, &w.id)?;
    assert_eq!(failed.status, "failed");
    assert!(!failed.sent && failed.thread.is_empty() && failed.turn.is_empty());
    assert_eq!(event_count(&mid, "review_report")?, 0);
    Ok((mid, w, path, bytes))
}

fn recover_and_approve(early: bool) -> Result<()> {
    let mut q = request()?;
    q["structure"] = json!(if early { "small" } else { "full" });
    q["owner"] = json!("external");
    q["maxFixes"] = json!(0);
    let (mid, old, path, bytes) = lost_before_dispatch(q)?;
    if early {
        fs::write(&path, &bytes)?;
    }
    tick()?;
    let s = status(&mid)?;
    assert_eq!(s["phase"], "blocked");
    assert_eq!(s["reviewer"]["id"], old.id);
    assert_eq!(s["rolesCovered"], false);
    assert!(s["checks"].is_null());
    let stale = resume_request(&s);
    if !early {
        assert!(execute(&stale).is_err());
        fs::write(&path, [&bytes[..], b"\n"].concat())?;
        assert!(execute(&stale).is_err());
        fs::write(&path, &bytes)?;
        decide(&mid, "pause", json!({}))?;
        assert!(execute(&resume_request(&status(&mid)?)).is_err());
        decide(&mid, "resume", json!({}))?;
        assert!(execute(&stale).is_err());
    }
    let binding = decide(&mid, "bind", json!({}))?;
    let restored = status(&mid)?;
    assert_eq!(restored["verification"]["state"], "passed");
    let mut op = resume_request(&restored);
    op["token"] = binding["token"].clone();
    let result = execute(&op)?;
    assert_eq!(result["phase"], "reviewing");
    assert!(text(&restored["verification"], "summary").contains("reverify"));
    assert_eq!(execute(&op)?, result);
    assert!(execute(&resume_request(&restored)).is_err());
    tick()?;
    let now = status(&mid)?;
    assert_eq!(now["rolesCovered"], false);
    assert_eq!(now["verification"]["attempt"], s["verification"]["attempt"]);
    assert_eq!(now["candidate"], s["candidate"]);
    assert_eq!(event_count(&mid, "review_report")?, 0);
    assert!(now["checks"].is_null());
    let reviewer = claim("review")?;
    assert_ne!(old.instance, reviewer.instance);
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    assert!(agent::tool(&old, "forge_mission_context", &id(), &json!({})).is_err());
    assert!(agent::tool(&old, "forge_verdict", &id(), &json!({})).is_err());
    let checks = json!([{"criterion":"核对结果","status":"pass","actual":"符合","evidence":"重新取证并核对"}]);
    assert!(agent::tool(&reviewer, "forge_verdict", &id(), &json!({"checks":checks})).is_err());
    let ctx = agent::tool(&reviewer, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(
        ctx["verification"]["receipt"],
        restored["verification"]["receipt"]
    );
    assert_eq!(ctx["verification"]["attempt"], op["attempt"]);
    assert_eq!(ctx["verification"]["seq"], op["seq"]);
    agent::tool(&reviewer, "forge_verdict", &id(), &json!({"checks":checks}))?;
    complete(reviewer)?;
    let ready = status(&mid)?;
    assert_eq!(ready["phase"], "ready");
    assert_eq!(ready["candidate"]["approval"], 0);
    assert_eq!(ready["rolesCovered"], true);
    let roles = ready["roleRequirements"].as_array().unwrap();
    assert_eq!(
        roles.iter().find(|p| p["role"] == "review").unwrap()["started"],
        1
    );
    assert_eq!(event_count(&mid, "verification.read")?, 1);
    assert_eq!(event_count(&mid, "review_report")?, 1);
    assert_eq!(event_count(&mid, "verification.result")?, 1);
    assert_eq!(event_count(&mid, "delivered")?, 0);
    let approve = json!({"token":binding["token"],"seq":op["seq"],"confirm":true,"checks":checks});
    decide(&mid, "approve", approve.clone())?;
    assert!(decide(&mid, "approve", approve).is_err());
    assert_eq!(execute(&op)?, result);
    let done = decide(&mid, "pickup", json!({}))?;
    assert_eq!(done["phase"], "delivered");
    assert_eq!(done["verification"]["attempt"], op["attempt"]);
    assert_eq!(done["lead"]["rev"], 1);
    assert_eq!(done["questions"], 0);
    assert_eq!(done["fixes"], 0);
    assert_eq!(event_count(&mid, "delivered")?, 1);
    Ok(())
}

#[test]
fn restored_before_tick_still_requires_a_real_review() -> Result<()> {
    recover_and_approve(true)
}

fn format_failure(why: &str, src: &str) -> Result<()> {
    let mut q = request()?;
    q["structure"] = json!("small");
    let code = format!("fn f() {{\n\n\n    println!({src});\n}}\n");
    fs::write(
        PathBuf::from(text(&q, "project")).join("next-forge/src/lib.rs"),
        &code,
    )?;
    let mid = staged(q)?;
    let log = format!(
        "error: {why}\n  --> src\\lib.rs:4:21\nerror: could not compile `next-forge` (lib) due to 1 previous error\n"
    );
    let first = status(&mid)?;
    sample_log(&mid, true, &log)?;
    let s = status(&mid)?;
    assert_eq!(s["fixes"], 1, "{why}");
    assert!(s["reviewer"].is_null());
    assert_eq!(s["supervision"]["repairPending"], true);
    let inspector = claim("inspector")?;
    let ctx = agent::tool(&inspector, "forge_mission_context", &id(), &json!({}))?;
    let feedback = &ctx["verificationFeedback"];
    assert!(text(feedback, "facts").contains(why));
    assert!(text(feedback, "facts").contains("src\\lib.rs:4:21"));
    assert_eq!(feedback["attempt"], first["verification"]["attempt"]);
    assert_eq!(feedback["seq"], first["candidate"]["seq"]);
    assert_eq!(feedback["digest"], first["candidate"]["digest"]);
    receipt(&inspector, true)?;
    complete(inspector)?;
    let w = claim("lead")?;
    let next = agent::tool(&w, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(next["verificationFeedback"], *feedback);
    agent::tool(
        &w,
        "forge_response",
        &id(),
        &json!({"findingId":next["supervision"]["finding"]["id"],
        "decision":"同意","nextAction":"修复格式串"}),
    )?;
    let file = PathBuf::from(&w.path).join("next-forge/src/lib.rs");
    assert_eq!(fs::read_to_string(&file)?, code);
    fs::write(file, "fn f() { println!(\"{}\", 1); }\n")?;
    finish_lead(w)?;
    sample(&mid, false)?;
    report(claim("review")?, "pass", "格式串已改", "核对源码和同版结果")?;
    let end = decide(&mid, "pickup", json!({}))?;
    assert_eq!(end["phase"], "delivered");
    assert_eq!(end["fixes"], 1);
    assert_eq!(end["questions"], 0);
    assert_ne!(end["candidate"]["digest"], feedback["digest"]);
    assert_ne!(end["verification"]["attempt"], feedback["attempt"]);
    Ok(())
}

#[test]
fn unmatched_format_brace_reaches_inspector_and_repair() -> Result<()> {
    format_failure("invalid format string: unmatched `}` found", r#""}""#)
}

#[test]
fn format_arity_reaches_inspector_and_repair() -> Result<()> {
    format_failure(
        "1 positional argument in format string, but no arguments were given",
        r#""{}""#,
    )?;
    format_failure("argument never used", r#""hello", 1"#)
}

#[test]
fn a_local_span_does_not_make_a_missing_include_or_tool_repairable() -> Result<()> {
    for diagnosis in [
        "couldn't read `src\\driver\\../../../companion-rust/profiles/goal/Goal.txt`: The system cannot find the file specified. (os error 2)",
        "environment variable `OUT_DIR` not defined at compile time",
        "linker `rust-lld` not found",
        "failed to download offline dependency",
        "internal compiler error",
        "unclassified failure",
        "invalid format string: unmatched `}` found\nnote: not a primary span",
        "invalid format string: unmatched `}` found\n --> src/missing.rs:1:1\nnote: in expansion",
    ] {
        let q = request()?;
        let dir = PathBuf::from(text(&q, "project")).join("next-forge/src/driver");
        fs::create_dir(&dir)?;
        fs::write(
            dir.join("goal.rs"),
            "\n\n\n\nconst GOAL: &str = include_str!(\"../../../companion-rust/profiles/goal/Goal.txt\");\n",
        )?;
        let mid = staged(q)?;
        let log = format!(
            "error: {diagnosis}\n --> src\\driver\\goal.rs:5:21\nerror: could not compile `next-forge` (lib) due to 1 previous error\n"
        );
        sample_log(&mid, true, &log)?;
        let s = status(&mid)?;
        assert_eq!(s["phase"], "blocked");
        assert_eq!(s["verification"]["state"], "unavailable");
        assert_eq!(s["fixes"], 0);
        assert_eq!(s["questions"], 0);
        assert!(s["reviewer"].is_null());
    }
    Ok(())
}

#[test]
fn restored_after_block_needs_exact_original_and_fresh_authority() -> Result<()> {
    recover_and_approve(false)
}

#[test]
fn unrelated_start_failure_or_restart_is_not_a_receipt_hold() -> Result<()> {
    for sent in [false, true] {
        let mid = staged(request()?)?;
        let path = sample(&mid, false)?;
        let mut w = engine::next_on(&mut store::db()?)?.context("没有审查")?;
        if sent {
            w.sent = true;
            store::save(&store::db()?, &mut w)?;
            store::record(&store::db()?, &w, "turn.dispatch", json!({}))?;
        }
        // Even an identical human-readable reason is not the typed preparation failure.
        engine::break_run(&w, "复验凭据复核未通过：主机中断")?;
        tick()?;
        let s = status(&mid)?;
        assert_eq!(s["phase"], "blocked");
        assert_eq!(
            s["reviewer"]["status"],
            if sent { "unknown" } else { "failed" }
        );
        assert!(execute(&resume_request(&s)).is_err());
        fs::remove_file(path)?;
        assert!(execute(&resume_request(&s)).is_err());
        assert!(engine::next_on(&mut store::db()?)?.is_none());
    }
    Ok(())
}

#[test]
fn stopped_changed_or_dispatched_instance_cannot_restart() -> Result<()> {
    for reason in [
        "cancel",
        "instance",
        "dispatch",
        "unknown",
        "claim",
        "other_block",
    ] {
        let (mid, old, path, bytes) = lost_before_dispatch(request()?)?;
        tick()?;
        fs::write(path, bytes)?;
        let s = status(&mid)?;
        let c = store::db()?;
        match reason {
            "cancel" => {
                decide(&mid, "cancel", json!({}))?;
            }
            "instance" | "unknown" => {
                let mut w = store::load(&c, &old.id)?;
                if reason == "instance" {
                    w.instance = id();
                } else {
                    w.status = "unknown".into();
                }
                store::save(&c, &mut w)?;
            }
            "dispatch" => {
                store::record(&c, &old, "turn.dispatch", json!({"instance":old.instance}))?
            }
            "claim" => {
                c.execute(
                    "DELETE FROM events WHERE kind='instance.claimed' AND work=?",
                    [&old.id],
                )?;
            }
            _ => log(&c, &load(&c, &mid)?, "blocked", Value::Null)?,
        }
        assert!(execute(&resume_request(&s)).is_err(), "{reason}");
        assert!(engine::next_on(&mut store::db()?)?.is_none());
        assert_eq!(event_count(&mid, "review_report")?, 0);
    }
    Ok(())
}
