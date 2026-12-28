//! Submit through scoped tools. Change one stored object only to test rejection.
use super::*;

const REPORT: &str = "UPDATE mission_log SET body=json_set(body,'$.data.checks[0].actual','changed') WHERE json_extract(body,'$.event')='review_report'";
const OP: &str = "UPDATE mission_ops SET body='{}' WHERE id=(SELECT json_extract(body,'$.data.op') FROM mission_log WHERE json_extract(body,'$.event')='review_report')";
const READ: &str = "DELETE FROM mission_log WHERE json_extract(body,'$.event')='verification.read'";

fn submitted(outcome: &str, external: bool) -> Result<String> {
    let mut q = request()?;
    if external {
        q["owner"] = json!("external");
    }
    let mid = staged(q)?;
    sample(&mid, false)?;
    let mut reviewer = claim("review")?;
    let ctx = agent::tool(&reviewer, "forge_mission_context", &id(), &json!({}))?;
    let checks = json!([{"criterion":ctx["criteria"][0],"status":outcome,"actual":"复核候选","evidence":"原始审查依据"}]);
    agent::tool(&reviewer, "forge_verdict", &id(), &json!({"checks":checks}))?;
    reviewer.status = "done".into();
    store::save(&store::db()?, &mut reviewer)?;
    Ok(mid)
}

fn stopped(mid: &str) -> Result<()> {
    tick()?;
    let s = status(mid)?;
    assert_eq!(s["phase"], "blocked");
    assert_eq!(s["verification"]["state"], "unavailable");
    assert_eq!(s["fixes"], 0);
    assert_eq!(s["questions"], 0);
    assert_eq!(
        event_count(mid, "ready")? + event_count(mid, "delivered")?,
        0
    );
    assert!(execute(&resume_request(&s)).is_err());
    Ok(())
}

#[test]
fn neither_direction_of_cached_verdict_flip_can_advance() -> Result<()> {
    for (actual, cached) in [("fail", "pass"), ("pass", "fail")] {
        let mid = submitted(actual, false)?;
        assert_eq!(
            store::db()?.execute(
                "UPDATE missions SET body=json_set(body,'$.verdict[0].status',?) WHERE id=?",
                params![cached, mid]
            )?,
            1
        );
        stopped(&mid)?;
    }
    for (outcome, phase) in [("pass", "delivered"), ("fail", "working")] {
        let mid = submitted(outcome, false)?;
        tick()?;
        assert_eq!(status(&mid)?["phase"], phase);
    }
    Ok(())
}

#[test]
fn normal_recovery_and_explicit_approval_check_same_originals() -> Result<()> {
    for sql in [REPORT, OP, READ] {
        let mid = submitted("pass", false)?;
        assert!(store::db()?.execute(sql, [])? > 0);
        stopped(&mid)?;

        let (s, path, bytes, _) = interrupted("pass", false, 0)?;
        fs::write(path, bytes)?;
        assert!(store::db()?.execute(sql, [])? > 0);
        assert!(execute(&resume_request(&s)).is_err());

        let mid = submitted("pass", true)?;
        tick()?;
        let s = status(&mid)?;
        assert_eq!(s["phase"], "ready");
        assert!(store::db()?.execute(sql, [])? > 0);
        assert!(
            decide(
                &mid,
                "approve",
                json!({"seq":s["candidate"]["seq"],"checks":s["checks"],"confirm":true})
            )
            .is_err()
        );
        assert_eq!(event_count(&mid, "delivered")?, 0);
    }
    Ok(())
}

#[test]
fn limits_and_advice_cannot_consume_a_broken_verdict_receipt() -> Result<()> {
    for advice in [true, false] {
        let mut q = request()?;
        if !advice {
            q["maxFixes"] = json!(0);
        }
        let mid = staged(q)?;
        sample(&mid, false)?;
        report(
            claim("review")?,
            if advice { "blocked" } else { "fail" },
            "未通过",
            "审查依据",
        )?;
        let s = status(&mid)?;
        assert!(store::db()?.execute(OP, [])? > 0);
        if advice {
            assert!(s["help"]["seq"].is_i64());
            assert!(
                decide(
                    &mid,
                    "advise",
                    json!({"seq":s["help"]["seq"],"text":"修复输入"})
                )
                .is_err()
            );
        } else {
            assert!(execute(&extend(&s, 1)).is_err());
        }
        assert_eq!(status(&mid)?["fixes"], 0);
    }
    Ok(())
}

#[test]
fn distinct_external_checks_survive_revocation_but_not_corruption_at_claim() -> Result<()> {
    for damage in [
        None,
        Some(REPORT),
        Some(OP),
        Some(READ),
        Some(
            "UPDATE mission_log SET body=json_set(body,'$.data.detail.by','operator') WHERE json_extract(body,'$.event')='delivered'",
        ),
        Some("DELETE FROM mission_ops WHERE json_extract(body,'$.phase')='delivered'"),
        Some("UPDATE ops SET signature='wrong' WHERE json_extract(body,'$.cmd')='approve_release'"),
        Some("UPDATE missions SET body=json_set(body,'$.approval_checks[0].actual','changed')"),
    ] {
        let mid = submitted("pass", true)?;
        tick()?;
        let token = decide(&mid, "bind", json!({}))?["token"].clone();
        let s = status(&mid)?;
        assert_eq!(s["phase"], "ready");
        let mut checks = s["checks"].clone();
        checks[0]["actual"] = json!("外部实测");
        checks[0]["evidence"] = json!("验收记录");
        decide(
            &mid,
            "approve",
            json!({"token":token,"seq":s["candidate"]["seq"],"checks":checks,"confirm":true}),
        )?;
        decide(&mid, "revoke", json!({}))?;
        assert!(decide(&mid, "pickup", json!({"token":token})).is_err());
        let end = decide(&mid, "pickup", json!({}))?;
        assert_eq!(end["checks"], checks);
        assert_eq!(end["reviewChecks"], s["checks"]);
        let mut c = store::db()?;
        let lead = text(&s["lead"], "id");
        clearance::dependency(&c, lead, 1)?;
        let mut job = dispatch::tests::job("join", 0, 2);
        dispatch::configure(&c, &mut job, &json!({"waits":[{"id":lead,"rev":1}]}), true)?;
        store::save(&c, &mut job)?;
        let selected = dispatch::preflight(&c)?.unwrap();
        if let Some(sql) = damage {
            assert!(c.execute(sql, [])? > 0);
            assert!(store::tx_on(&mut c, |db| selected.confirm(db))?.is_none());
            assert!(engine::next_on(&mut c)?.is_none());
            dispatch::tests::assert_unclaimed(&c, "join")?;
            assert!(clearance::dependency(&c, lead, 1).is_err());
            assert!(decide(&mid, "pickup", json!({})).is_err());
        } else {
            assert_eq!(engine::next_on(&mut c)?.unwrap().id, "join");
        }
    }
    Ok(())
}

#[test]
fn replay_returns_the_old_receipt_not_new_authority() -> Result<()> {
    let mid = submitted("pass", true)?;
    tick()?;
    let token = decide(&mid, "bind", json!({}))?["token"].clone();
    let s = status(&mid)?;
    let approval = json!({"cmd":"mission","action":"approve","op":id(),"id":mid,
        "token":token,"seq":s["candidate"]["seq"],"checks":s["checks"],
        "confirm":true,"epoch":s["epoch"]});
    let receipt = execute(&approval)?;
    assert_eq!(receipt["phase"], "delivered");
    assert_eq!(store::db()?.execute(OP, [])?, 1);
    assert_eq!(execute(&approval)?, receipt);
    assert!(decide(&mid, "pickup", json!({"token":token})).is_err());
    assert!(clearance::dependency(&store::db()?, text(&s["lead"], "id"), 1).is_err());
    decide(&mid, "revoke", json!({}))?;
    assert!(execute(&approval).is_err());
    assert_eq!(event_count(&mid, "delivered")?, 1);
    assert_eq!(status(&mid)?["fixes"], 0);
    Ok(())
}

#[test]
fn stale_preflight_never_confers_disposition_authority() -> Result<()> {
    for approve in [true, false] {
        let mid = submitted(if approve { "pass" } else { "fail" }, approve)?;
        if approve {
            tick()?;
        }
        let mut c = store::db()?;
        let mut m = load(&c, &mid)?;
        let w = store::load(&c, &m.lead)?;
        let packet = flow::packet(&c, &m, &w)?;
        assert_eq!(c.execute(OP, [])?, 1);
        let tx = c.transaction()?;
        let q = json!({"action":"approve","checks":m.verdict,"seq":w.candidate_seq,"op":id(),"confirm":true});
        let result = if approve {
            flow::change(&tx, &mut m, &q, Some(&packet))
        } else {
            flow::advance(&tx, &mut m, &w, &packet)
        };
        assert!(result.is_err());
        assert_eq!(m.fixes, 0);
        assert_eq!(m.questions, 0);
        assert_eq!(store::load(&tx, &w.id)?.approval_seq, 0);
        tx.rollback()?;
    }
    Ok(())
}

const FOOTER: &str = "error: could not compile `next-forge` (lib) due to 1 previous error";

#[test]
fn local_diagnostics_follow_sealed_source_not_error_vocabulary() -> Result<()> {
    for (why, line, token) in [
        (
            "struct fields are separated by `,`",
            "struct S { a: u8; b: u8 }",
            ";",
        ),
        (
            "cannot find derive macro `Serialize` in this scope",
            "#[derive(Serialize)] struct S;",
            "Serialize",
        ),
        (
            "visibility qualifiers are not permitted here",
            "enum E { pub A }",
            "pub",
        ),
        (
            "cannot find macro `registry` in this scope",
            "fn f() { registry!(); }",
            "registry",
        ),
    ] {
        let mut q = request()?;
        q["structure"] = json!("small");
        fs::write(
            PathBuf::from(text(&q, "project")).join("next-forge/src/lib.rs"),
            line,
        )?;
        let mid = staged(q)?;
        let first = status(&mid)?;
        let location = format!("src\\lib.rs:1:{}", line.find(token).unwrap() + 1);
        sample_log(
            &mid,
            true,
            &format!("error: {why}\n --> {location}\n  |\n1 | {line}\n{FOOTER}\n"),
        )?;
        let s = status(&mid)?;
        assert_eq!(s["fixes"], 1, "{why}");
        assert_eq!(s["supervision"]["repairPending"], true);
        assert!(s["reviewer"].is_null());
        let inspector = claim("inspector")?;
        let ctx = agent::tool(&inspector, "forge_mission_context", &id(), &json!({}))?;
        let fact = &ctx["verificationFeedback"];
        assert!(text(fact, "facts").contains(why) && text(fact, "facts").contains(&location));
        assert_eq!(fact["attempt"], first["verification"]["attempt"]);
        receipt(&inspector, true)?;
        complete(inspector)?;
        let w = claim("lead")?;
        let next = agent::tool(&w, "forge_mission_context", &id(), &json!({}))?;
        assert_eq!(next["verificationFeedback"], *fact);
        agent::tool(
            &w,
            "forge_response",
            &id(),
            &json!({"findingId":next["supervision"]["finding"]["id"],"decision":"同意","nextAction":"修复源码"}),
        )?;
        fs::write(
            PathBuf::from(&w.path).join("next-forge/src/lib.rs"),
            "struct S;",
        )?;
        finish_lead(w)?;
        sample(&mid, false)?;
        report(claim("review")?, "pass", "修正", "核实新版")?;
        let end = decide(&mid, "pickup", json!({}))?;
        assert_eq!(end["fixes"], 1);
        assert_eq!(end["questions"], 0);
        assert_ne!(end["candidate"]["digest"], fact["digest"]);
        assert_ne!(end["verification"]["attempt"], fact["attempt"]);
    }
    Ok(())
}

#[test]
fn a_span_alone_does_not_prove_a_candidate_defect() -> Result<()> {
    for log in [
        format!("error: linker `rust-lld` not found\n --> src/lib.rs:1:1\n{FOOTER}"),
        format!("error: failed to download offline dependency\n --> src/lib.rs:1:1\n{FOOTER}"),
        format!(
            "error: environment variable `OUT_DIR` not defined at compile time\n --> src/lib.rs:1:1\n{FOOTER}"
        ),
        format!("error: file not found for module `missing`\n --> src/lib.rs:1:1\n{FOOTER}"),
        format!("error: expected identifier\n --> src/lib.rs:40:1\n{FOOTER}"),
        format!("error: expected identifier\n --> src/lib.rs:1:9999\n{FOOTER}"),
        format!(
            "error: expected identifier\n --> src/lib.rs:1:1\n{}",
            FOOTER.replace("1 previous error", "2 previous errors")
        ),
        format!(
            "error: expected identifier\n --> src/lib.rs:1:1\n{}",
            FOOTER.replace("next-forge", "other-next-forge")
        ),
        format!("error: expected identifier\n --> src/lib.rs:1:1\n  |\n1 | unrelated\n{FOOTER}"),
        format!("error: expected identifier\n --> ../src/lib.rs:1:1\n{FOOTER}"),
        "error: expected identifier\n --> src/lib.rs:1:1\n".into(),
    ] {
        let mid = staged(request()?)?;
        sample_log(&mid, true, &log)?;
        let s = status(&mid)?;
        assert_eq!(s["verification"]["state"], "unavailable", "{log}");
        assert_eq!(s["fixes"], 0);
        assert_eq!(s["questions"], 0);
    }
    Ok(())
}
