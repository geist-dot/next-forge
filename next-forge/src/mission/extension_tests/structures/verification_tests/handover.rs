//! Claim / prepare / turn.dispatch boundaries, without a model process.
use super::*;

fn review_case(structure: &str) -> Result<(String, Work, PathBuf)> {
    let mut q = request()?;
    q["owner"] = json!("external");
    q["maxFixes"] = json!(0);
    q["structure"] = json!(structure);
    let mid = staged(q)?;
    let path = sample(&mid, false)?;
    let w = take()?;
    Ok((mid, w, path))
}

fn take() -> Result<Work> {
    let w = engine::next_on(&mut store::db()?)?.context("没有审查排队")?;
    assert_eq!(w.duty, "review");
    assert_eq!(w.status, "starting");
    Ok(w)
}

fn dispatch(w: &Work) -> Result<bool> {
    let tid = id();
    driver::register_dispatch(w, &tid, json!({"thread":tid}))
}

fn dispatches(mid: &str) -> Result<i64> {
    Ok(store::db()?.query_row("SELECT count(*) FROM events e JOIN works w ON e.work=w.id
        WHERE e.kind='turn.dispatch' AND json_extract(w.body,'$.mission')=? AND json_extract(w.body,'$.duty')='review'",
        [mid],|r|r.get(0))?)
}

fn finish_review(mid: &str, w: &Work, external: bool) -> Result<()> {
    workspace::prepare(w)?;
    assert!(!dispatch(w)?);
    assert_eq!(dispatches(mid)?, 1);
    let c = store::db()?;
    let mut current = store::load(&c, &w.id)?;
    assert!(current.sent && !current.thread.is_empty());
    current.status = "running".into();
    current.turn = id();
    store::save(&c, &mut current)?;
    let checks = report(current, "pass", "满足", "核对同版复验及实物")?;
    let s = status(mid)?;
    assert_eq!(s["rolesCovered"], true);
    assert_eq!(event_count(mid, "verification.result")?, 1);
    assert_eq!(event_count(mid, "verification.read")?, 1);
    assert_eq!(event_count(mid, "review_report")?, 1);
    assert_eq!(s["lead"]["rev"], 1);
    assert_eq!(s["questions"], 0);
    assert_eq!(s["fixes"], 0);
    assert_eq!(s["maxFixes"], 0);
    if external {
        assert_eq!(s["phase"], "ready");
        assert_eq!(s["candidate"]["approval"], 0);
        assert_eq!(event_count(mid, "delivered")?, 0);
        let approve = json!({"seq":s["candidate"]["seq"],"confirm":true,"checks":checks});
        decide(mid, "approve", approve.clone())?;
        assert!(decide(mid, "approve", approve).is_err());
    }
    assert_eq!(decide(mid, "pickup", json!({}))?["phase"], "delivered");
    assert_eq!(event_count(mid, "delivered")?, 1);
    Ok(())
}

fn pause_case(copied: bool, revoke: bool) -> Result<()> {
    let (mid, old, _) = review_case(if copied { "full" } else { "small" })?;
    let token = decide(&mid, "bind", json!({}))?["token"].clone();
    let prior = status(&mid)?;
    if copied {
        workspace::prepare(&old)?;
    }
    decide(&mid, if revoke { "revoke" } else { "pause" }, json!({}))?;
    let error = if copied {
        dispatch(&old).unwrap_err()
    } else {
        workspace::prepare(&old).unwrap_err()
    };
    engine::break_run(&old, &format!("{error:#}"))?;
    tick()?;
    let paused = status(&mid)?;
    assert_eq!(paused["phase"], "paused");
    assert_eq!(paused["verification"]["state"], "passed");
    assert_eq!(dispatches(&mid)?, 0);
    assert!(agent::tool(&old, "forge_mission_context", &id(), &json!({})).is_err());
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    if revoke {
        assert!(decide(&mid, "resume", json!({"token":token})).is_err());
    }
    let q = json!({"cmd":"mission","id":mid,"action":"resume","op":id(),"epoch":paused["epoch"]});
    let ack = execute(&q)?;
    tick()?;
    assert_eq!(execute(&q)?, ack);
    assert!(decide(&mid, "resume", json!({})).is_err());
    tick()?;
    let now = status(&mid)?;
    assert_eq!(now["phase"], "reviewing", "{}", now["reason"]);
    assert_eq!(now["candidate"], prior["candidate"]);
    assert_eq!(
        now["verification"]["ticket"],
        prior["verification"]["ticket"]
    );
    assert_eq!(
        now["verification"]["receipt"],
        prior["verification"]["receipt"]
    );
    assert_eq!(event_count(&mid, "verification.prepare_interrupted")?, 0);
    let fresh = take()?;
    assert_ne!(fresh.instance, old.instance);
    assert!(dispatch(&old).is_err());
    engine::break_run(&old, "late")?;
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    finish_review(&mid, &fresh, !revoke)
}

#[test]
fn pause_before_copy_resumes_verified_candidate_once() -> Result<()> {
    pause_case(false, false)
}
#[test]
fn pause_or_revoke_after_copy_prevents_dispatch_until_resume() -> Result<()> {
    pause_case(true, true)?;
    pause_case(true, false)
}
#[test]
fn cancelled_sent_or_unknown_is_never_redispatched() -> Result<()> {
    let (mid, w, _) = review_case("small")?;
    workspace::prepare(&w)?;
    decide(&mid, "cancel", json!({}))?;
    assert!(!matches!(dispatch(&w), Ok(false)));
    assert_eq!(dispatches(&mid)?, 0);
    tick()?;
    assert_eq!(status(&mid)?["phase"], "cancelled");
    let (mid, w, _) = review_case("small")?;
    workspace::prepare(&w)?;
    assert!(!dispatch(&w)?);
    decide(&mid, "pause", json!({}))?;
    engine::break_run(&w, "未收到回执")?;
    decide(&mid, "resume", json!({}))?;
    tick()?;
    assert_eq!(status(&mid)?["reviewer"]["status"], "unknown");
    assert!(execute(&resume_request(&status(&mid)?)).is_err());
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    assert!(dispatch(&w).is_err());
    assert_eq!(dispatches(&mid)?, 1);
    Ok(())
}
#[test]
fn dispatch_rechecks_credential_and_instance_after_prepare() -> Result<()> {
    let (mid, w, path) = review_case("small")?;
    workspace::prepare(&w)?;
    let mut stale = w.clone();
    stale.instance = id();
    assert!(dispatch(&stale).is_err());
    let bytes = fs::read(&path)?;
    fs::remove_file(&path)?;
    let err = dispatch(&w).unwrap_err();
    engine::break_run(&w, &format!("{err:#}"))?;
    tick()?;
    let s = status(&mid)?;
    assert_eq!(s["phase"], "blocked");
    assert_eq!(dispatches(&mid)?, 0);
    assert!(execute(&resume_request(&s)).is_err());
    fs::write(path, bytes)?;
    execute(&resume_request(&s))?;
    finish_review(&mid, &take()?, true)
}

#[test]
fn resumed_before_driver_exit_cannot_dispatch_on_missing_proof() -> Result<()> {
    let (mid, w, path) = review_case("small")?;
    workspace::prepare(&w)?;
    decide(&mid, "pause", json!({}))?;
    let err = dispatch(&w).unwrap_err();
    decide(&mid, "resume", json!({}))?;
    tick()?;
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    let bytes = fs::read(&path)?;
    fs::remove_file(&path)?;
    engine::break_run(&w, &format!("{err:#}"))?;
    tick()?;
    let s = status(&mid)?;
    assert_eq!(s["phase"], "blocked");
    assert!(execute(&resume_request(&s)).is_err());
    assert_eq!(dispatches(&mid)?, 0);
    fs::write(path, bytes)?;
    execute(&resume_request(&s))?;
    finish_review(&mid, &take()?, true)
}

#[test]
fn normal_review_dispatch_binds_once_with_no_pause() -> Result<()> {
    let (mid, w, _) = review_case("small")?;
    finish_review(&mid, &w, true)?;
    assert_eq!(event_count(&mid, "verification.review_resumed")?, 0);
    assert!(dispatch(&w).is_err());
    assert_eq!(dispatches(&mid)?, 1);
    Ok(())
}
