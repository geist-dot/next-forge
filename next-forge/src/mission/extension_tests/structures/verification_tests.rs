//! Isolated protocol fixtures only. No child processes or real approvals.
//! The executable lab exercises the actual installed toolchain and QA files.
use super::*;
use crate::mission::verification as v;

mod doctests;
mod handover;
mod integrity;
mod recovery;

pub(super) fn request() -> Result<Value> {
    let dir = env::temp_dir().join(id());
    fs::create_dir(&dir)?;
    TEST_ROOT.set(Some(dir));
    init()?;
    let project = env::temp_dir().join(id());
    fs::create_dir(&project)?;
    fs::write(project.join("base"), "original")?;
    fs::create_dir_all(project.join("next-forge/src"))?;
    fs::write(project.join("next-forge/src/lib.rs"), "fn f() {}")?;
    fs::write(
        root().join("fixture.json"),
        r#"{"id":"forge-offline-v1","tools":{"cargo":{"path":"test"}}}"#,
    )?;
    Ok(
        json!({"cmd":"mission_new","op":id(),"verification":"forge-offline-v1","mode":"copy",
      "confirm":true,"project":project,"prompt":"交付一份结果","releaseRules":{"criteria":["核对结果"]}}),
    )
}

pub(super) fn staged(q: Value) -> Result<String> {
    let mid = required(&execute(&q)?, "id", 100)?;
    if q["structure"] == "full" {
        plan("planning", "检查")?;
        check(true)?;
        plan("dispatching", "分别核对")?;
    } else if q["structure"] == "small" {
        check(false)?;
    }
    let lead = claim("lead")?;
    finish_lead(lead)?;
    assert_eq!(status(&mid)?["verification"]["state"], "pending");
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    Ok(mid)
}

fn claim_test(mid: &str) -> Result<String> {
    let view = status(mid)?;
    let id = required(&view["verification"], "attempt", 40)?;
    assert_eq!(
        store::db()?.execute(
            "UPDATE verification_runs SET state='running' WHERE id=? AND state='pending'",
            [&id]
        )?,
        1
    );
    Ok(id)
}

fn suite_log() -> String {
    let mut log = String::new();
    for group in include_str!("../../verification/required.txt")
        .replace("\r\n", "\n")
        .trim()
        .split("\n\n")
    {
        let mut lines = group.lines();
        let label = lines.next().unwrap();
        log.push_str(&format!("{label}\n"));
        let mut count = 0;
        for name in lines {
            log.push_str(&format!("test {name} ... ok\n"));
            count += 1;
        }
        let ignored = if label.ends_with("src/main.rs") {
            log.push_str("test render::gpu_test::million_events_offscreen ... ignored, requires local display adapter\n");
            1
        } else {
            0
        };
        log.push_str(&format!("test result: ok. {count} passed; 0 failed; {ignored} ignored; 0 measured; 0 filtered out;\n"));
    }
    log
}

pub(super) fn sample(mid: &str, fail: bool) -> Result<PathBuf> {
    let mut log = suite_log();
    if fail {
        log.push_str("Running tests/order.rs\ntest order ... FAILED\ntest result: FAILED. 0 passed; 1 failed;\nerror: test failed\n")
    }
    sample_log(mid, fail, &log)
}

fn sample_log(mid: &str, fail: bool, log: &str) -> Result<PathBuf> {
    let attempt = claim_test(mid)?;
    let t = status(mid)?["verification"]["ticket"].clone();
    let dir = root().canonicalize()?.join("v").join(&attempt);
    let run = id();
    let copy = id();
    let exit = if fail { 101 } else { 0 };
    for (kind, key, outcome) in [
        ("suite", &run, if fail { "failed" } else { "passed" }),
        ("copy", &copy, "passed"),
    ] {
        let out = dir.join(kind);
        fs::create_dir_all(&out)?;
        fs::create_dir(dir.join(if kind == "copy" { "outer" } else { "inner" }))?;
        fs::write(out.join(format!(".next-test-{key}.json")),json!({"id":key,"schema":"next-qa/v1",
           "kind":"scratch","output":out,"workId":[0,1],"suite":if kind=="copy"{"forge-copy"}else{"forge"},
           "attempt":attempt}).to_string())?;
        fs::write(
            out.join(format!("status-{key}.json")),
            json!({"id":key,"outcome":outcome}).to_string(),
        )?;
        fs::write(
            out.join(format!("cleanup-{key}.json")),
            json!({"id":key,"outcome":outcome,"cleanup":"done"}).to_string(),
        )?;
    }
    let manifest: Value = serde_json::from_slice(&fs::read(
        PathBuf::from(text(&status(mid)?["candidate"], "path")).join("MANIFEST.json"),
    )?)?;
    fs::write(dir.join("tested.json"), manifest["files"].to_string())?;
    let cwd = dir
        .join("copy")
        .join(format!(".next-work-{copy}"))
        .join("p")
        .join("next-forge");
    fs::write(
        dir.join("run.json"),
        json!({"ticket":t,"outer":copy,"run":run,"exit":exit,
        "command":["test","test","--locked","--offline","--release","--target-dir",
            dir.join("suite").join(format!(".next-work-{run}")).join("t")],"cwd":cwd})
        .to_string(),
    )?;
    let path = dir.join("suite").join("forge.log");
    fs::write(&path, log)?;
    let seal = PathBuf::from(text(&status(mid)?["candidate"], "path"));
    let receipt = match v::audit(&t, exit, &seal) {
        Ok(receipt) => receipt,
        Err(e) => {
            v::record(
                mid,
                &attempt,
                json!({"state":"unavailable","reason":format!("{e:#}")}),
            )?;
            v::drive();
            return Ok(path);
        }
    };
    let result =
        json!({"state":receipt["state"],"reason":receipt["reason"],"exit":exit,"receipt":receipt});
    v::record(mid, &attempt, result.clone())?;
    assert!(v::record(mid, &attempt, result).is_err());
    v::drive();
    Ok(path)
}

#[test]
fn required_checks_belong_to_their_suite_not_the_total() -> Result<()> {
    let name = "binary_round_trip_and_archive_identity";
    let log = suite_log();
    assert!(log.contains(name));
    for wrong in [
        log.replace(&format!("{name} ... ok"), &format!("{name} ... ignored"))
            .replace(
                "ok. 1 passed; 0 failed; 0 ignored;",
                "ok. 0 passed; 0 failed; 1 ignored;",
            ),
        log.replace(name, "something_else"),
        format!(
            "{}Running tests/new.rs\ntest {name} ... ok\ntest result: ok. 1 passed; 0 failed;\n",
            log.replace(name, "something_else")
        ),
    ] {
        let mid = staged(request()?)?;
        sample_log(&mid, false, &wrong)?;
        let state = status(&mid)?;
        assert_eq!(state["verification"]["state"], "unavailable");
        assert!(text(&state, "reason").contains(name));
        assert_eq!(state["fixes"], 0);
        assert!(state["reviewer"].is_null());
    }
    let mid = staged(request()?)?;
    let more = log
        .replace(
            &format!("{name} ... ok"),
            &format!("{name} ... ok\ntest extra ... ok"),
        )
        .replace("ok. 1 passed;", "ok. 2 passed;");
    sample_log(&mid, false, &more)?;
    let view = status(&mid)?;
    assert_eq!(view["verification"]["state"], "passed");
    let required = &view["verification"]["receipt"]["checks"]["required"];
    assert_eq!(
        required["sha256"],
        view["verification"]["plan"]["requiredChecks"]
    );
    assert_eq!(required["passedBySuite"]["Running tests/archive.rs"], 2);
    Ok(())
}

#[test]
fn local_arity_error_reaches_inspection_and_new_candidate() -> Result<()> {
    let mut q = request()?;
    q["structure"] = json!("small");
    let source = "fn f() {}\n\nfn caller() {\n  f(42);\n}\n";
    fs::write(
        PathBuf::from(text(&q, "project")).join("next-forge/src/lib.rs"),
        source,
    )?;
    let mid = staged(q)?;
    let log = "error[E0061]: this function takes 0 arguments but 1 argument was supplied\n --> src\\lib.rs:4:3\n  |\n4 |   f(42);\nerror: could not compile 'next-forge' (lib) due to 1 previous error\n";
    let first = status(&mid)?;
    sample_log(&mid, true, log)?;
    let state = status(&mid)?;
    assert_eq!(state["fixes"], 1);
    assert!(state["reviewer"].is_null());
    assert_eq!(state["supervision"]["repairPending"], true);
    let inspector = claim("inspector")?;
    let ctx = agent::tool(&inspector, "forge_mission_context", &id(), &json!({}))?;
    let fact = &ctx["verificationFeedback"];
    assert_eq!(fact["attempt"], first["verification"]["attempt"]);
    assert_eq!(fact["digest"], first["candidate"]["digest"]);
    assert!(text(fact, "facts").contains("E0061") && text(fact, "facts").contains("lib.rs:4:3"));
    receipt(&inspector, true)?;
    complete(inspector)?;
    let w = claim("lead")?;
    let next = agent::tool(&w, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(next["verificationFeedback"], *fact);
    agent::tool(
        &w,
        "forge_response",
        &id(),
        &json!({"findingId":next["supervision"]["finding"]["id"],
        "decision":"核查","nextAction":"更正参数"}),
    )?;
    let file = PathBuf::from(&w.path).join("next-forge/src/lib.rs");
    assert_eq!(fs::read_to_string(&file)?, source);
    fs::write(file, source.replace("f(42)", "f()"))?;
    finish_lead(w)?;
    sample(&mid, false)?;
    report(claim("review")?, "pass", "符合", "重新核实")?;
    let end = decide(&mid, "pickup", json!({}))?;
    assert_ne!(end["candidate"]["digest"], fact["digest"]);
    assert_ne!(end["verification"]["attempt"], fact["attempt"]);
    assert_eq!(end["questions"], 0);
    assert_eq!(end["fixes"], 1);
    Ok(())
}

#[test]
fn missing_tools_or_shared_inputs_are_not_a_source_repair() -> Result<()> {
    for reason in [
        "error: couldn't read ../companion-rust/profiles/goal/Goal.txt",
        "error[E0463]: can't find crate for core",
        "error: linker link.exe not found",
        "error: failed to download offline dependency",
        "error[E0061]: bad call\n --> src/not_in_snapshot.rs:1:2\nerror: build failed",
        "error[E0061]: bad call\n --> src/lib.rs:1:2\nerror: could not compile 'unrelated-crate'",
        "error: couldn't read shared.rs\n --> src/lib.rs:1:2\nerror[E0061]: bad call",
    ] {
        let mid = staged(request()?)?;
        sample_log(&mid, true, &format!("{reason}\n --> src/lib.rs:1:2\n"))?;
        let s = status(&mid)?;
        assert_eq!(s["verification"]["state"], "unavailable");
        assert_eq!(s["fixes"], 0);
        assert!(s["reviewer"].is_null());
    }
    Ok(())
}

#[test]
fn only_confirmed_copy_and_pinned_installation() -> Result<()> {
    let req = request()?;
    for change in [
        json!({"review":false}),
        json!({"verification":null}),
        json!({"verification":"local.exe"}),
        json!({"confirm":false}),
        json!({"mode":"lab"}),
        json!({"token":"x"}),
        json!({"labSeed":"x"}),
        json!({"verification":{"command":"run"}}),
    ] {
        let mut q = req.clone();
        q.as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        assert!(execute(&q).is_err());
    }
    for path in [
        r"..\bad",
        r".cargo\config.toml",
        r"next-forge\build.rs",
        r"next-forge\cargo.exe",
    ] {
        assert!(
            format!("{}", v::inputs(&json!({(path):"bad"})).unwrap_err()).contains("安全")
                || format!("{}", v::inputs(&json!({(path):"bad"})).unwrap_err()).contains("夹带")
        );
    }
    assert!(
        v::inputs(&json!({r"next-native-isolated\qa\run_tests.py":"wrong"}))
            .unwrap_err()
            .to_string()
            .contains("不符")
    );
    let mid = staged(req)?;
    fs::write(root().join("fixture.json"), r#"{"id":"forge-offline-v1"}"#)?;
    v::drive();
    v::drive();
    let view = status(&mid)?;
    assert_eq!(view["phase"], "blocked");
    assert_eq!(view["verification"]["state"], "unavailable");
    assert!(text(&view, "reason").contains("换版"));
    assert_eq!(view["questions"], 0);
    assert_eq!(view["fixes"], 0);
    Ok(())
}

#[test]
fn verified_review_and_external_delivery_recheck_artifacts() -> Result<()> {
    let mut q = request()?;
    q["owner"] = json!("external");
    let mid = staged(q)?;
    let path = sample(&mid, false)?;
    let reviewer = claim("review")?;
    let ctx = agent::tool(&reviewer, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(ctx["verification"]["receipt"]["state"], "passed");
    let log = fs::read(&path)?;
    fs::write(&path, "stale")?;
    assert!(agent::tool(&reviewer, "forge_verdict", &id(), &json!({})).is_err());
    fs::write(&path, &log)?;
    let checks = report(reviewer, "pass", "符合", "独立检查")?;
    let view = status(&mid)?;
    let approve = json!({"seq":view["candidate"]["seq"],"confirm":true,"checks":checks});
    assert_eq!(view["phase"], "ready");
    fs::write(&path, "tampered")?;
    assert!(decide(&mid, "approve", approve.clone()).is_err());
    assert!(decide(&mid, "pickup", json!({})).is_err());
    fs::write(&path, &log)?;
    decide(&mid, "approve", approve.clone())?;
    assert!(decide(&mid, "approve", approve).is_err());
    let lead = store::load(&store::db()?, text(&view["lead"], "id"))?;
    clearance::dependency(&store::db()?, &lead.id, 1)?;
    fs::remove_file(&path)?;
    assert!(decide(&mid, "pickup", json!({})).is_err());
    assert!(clearance::dependency(&store::db()?, &lead.id, 1).is_err());
    Ok(())
}

#[test]
fn failure_uses_pending_inspection_and_identical_source_before_repair() -> Result<()> {
    for structure in ["small", "full"] {
        let mut q = request()?;
        q["structure"] = json!(structure);
        let mid = staged(q)?;
        sample(&mid, true)?;
        let first = status(&mid)?;
        assert_eq!(first["supervision"]["repairPending"], true);
        assert_eq!(first["fixes"], 1);
        assert!(first["reviewer"].is_null());
        let inspector = claim("inspector")?;
        assert!(engine::next_on(&mut store::db()?)?.is_none());
        assert!(receipt(&inspector, true).is_err());
        let ctx = agent::tool(&inspector, "forge_mission_context", &id(), &json!({}))?;
        let feedback = &ctx["verificationFeedback"];
        assert!(ctx.get("reviewFeedback").is_none() && text(feedback, "facts").contains("order"));
        receipt(&inspector, true)?;
        complete(inspector)?;
        if structure == "full" {
            plan("responding", "检查订单合计")?;
        }
        let w = claim("lead")?;
        let next = agent::tool(&w, "forge_mission_context", &id(), &json!({}))?;
        assert_eq!(next["verificationFeedback"], *feedback);
        agent::tool(
            &w,
            "forge_response",
            &id(),
            &json!({"findingId":next["supervision"]["finding"]["id"],
            "decision":"核查","nextAction":"修复"}),
        )?;
        finish_lead(w)?;
        let second = status(&mid)?;
        assert_ne!(second["candidate"]["digest"], feedback["digest"]);
        assert_ne!(second["candidate"]["seq"], feedback["seq"]);
        sample(&mid, false)?;
        report(claim("review")?, "pass", "符合", "独立核对")?;
        let end = decide(&mid, "pickup", json!({}))?;
        assert_eq!(end["phase"], "delivered");
        assert_eq!(end["questions"], 0);
        assert_eq!(end["lead"]["rev"], 2);
    }
    Ok(())
}

#[test]
fn no_retry_or_review_on_exhausted_failure() -> Result<()> {
    let mut q = request()?;
    q["maxFixes"] = json!(0);
    let mid = staged(q)?;
    sample(&mid, true)?;
    let state = status(&mid)?;
    assert_eq!(state["phase"], "blocked");
    assert!(state["reviewer"].is_null());
    assert_eq!(state["verification"]["state"], "failed");
    assert!(decide(&mid,"reverify",json!({"attempt":state["verification"]["attempt"],"seq":state["candidate"]["seq"],"confirm":true})).is_err());
    Ok(())
}

#[test]
fn lost_worker_paused_restart_single_retry_and_late_cancel() -> Result<()> {
    let req = request()?;
    let mid = staged(req.clone())?;
    let first = claim_test(&mid)?;
    let lock = fs::File::create_new(root().join("verifier.lock"))?;
    lock.lock()?;
    v::drive();
    assert_eq!(status(&mid)?["verification"]["state"], "running");
    let other = execute(&json!({"cmd":"mission_new","mode":"lab","op":id()}))?;
    let other_work = claim("lead")?;
    assert_eq!(other["id"], other_work.mission);
    decide(&mid, "pause", json!({}))?;
    drop(lock);
    v::drive();
    assert_eq!(status(&mid)?["phase"], "paused");
    decide(&mid, "resume", json!({}))?;
    v::drive();
    let state = status(&mid)?;
    assert_eq!(state["verification"]["state"], "unknown");
    let mut retry = json!({"cmd":"mission","action":"reverify","id":mid,"attempt":first,
        "seq":state["candidate"]["seq"],"epoch":state["epoch"],"op":id(),"confirm":true});
    let ticket = execute(&retry)?;
    assert_eq!(execute(&retry)?, ticket);
    retry["op"] = json!(id());
    assert!(execute(&retry).is_err());
    assert_ne!(ticket["attempt"], first);
    let second = claim_test(&mid)?;
    decide(&mid, "cancel", json!({}))?;
    v::record(&mid, &second, json!({"state":"unknown"}))?;
    v::drive();
    assert_eq!(status(&mid)?["phase"], "cancelled");
    assert!(decide(&mid, "pickup", json!({})).is_err());
    assert!(
        !PathBuf::from(text(&req, "project"))
            .join("result.txt")
            .exists()
    );
    Ok(())
}

#[test]
fn paused_proof_is_checked_again_and_reverify_cannot_use_previous_receipt() -> Result<()> {
    let mid = staged(request()?)?;
    decide(&mid, "pause", json!({}))?;
    let path = sample(&mid, false)?;
    assert_eq!(status(&mid)?["phase"], "paused");
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    let dir = path.parent().unwrap().parent().unwrap();
    let stamp = fs::read(dir.join("run.json"))?;
    let mut invalid: Value = serde_json::from_slice(&stamp)?;
    invalid["command"][0] = json!("not-cargo");
    fs::write(dir.join("run.json"), invalid.to_string())?;
    decide(&mid, "resume", json!({}))?;
    v::drive();
    let blocked = status(&mid)?;
    assert_eq!(blocked["phase"], "blocked");
    assert!(blocked["reviewer"].is_null());
    let mut retry = json!({"confirm":true,"attempt":blocked["verification"]["attempt"],
        "seq":blocked["candidate"]["seq"]});
    let mut wrong = retry.clone();
    wrong["attempt"] = json!(id());
    assert!(decide(&mid, "reverify", wrong).is_err());
    wrong = retry.clone();
    wrong["token"] = json!(id());
    assert!(decide(&mid, "reverify", wrong).is_err());
    let next = decide(&mid, "reverify", retry.take())?;
    assert_ne!(next["attempt"], blocked["verification"]["attempt"]);
    let second = sample(&mid, false)?;
    let new_file = second.parent().unwrap().parent().unwrap().join("run.json");
    fs::write(new_file, stamp)?;
    let current = status(&mid)?;
    assert_eq!(current["verification"]["state"], "unavailable");
    assert_eq!(current["lead"]["rev"], 1);
    assert!(claim("review").is_err());
    Ok(())
}

#[test]
fn late_approval_cannot_cross_even_an_identical_peer_resubmission() -> Result<()> {
    let mut q = request()?;
    q["peer"] = json!(true);
    let mid = required(&execute(&q)?, "id", 100)?;
    let submission = json!({"name":"proof.md","text":"original"});
    decide(&mid, "submit", submission.clone())?;
    let lead = claim("lead")?;
    agent::tool(&lead, "forge_mission_context", &id(), &json!({}))?;
    finish_lead(lead)?;
    decide(&mid, "pause", json!({}))?;
    sample(&mid, false)?;
    let first = status(&mid)?;
    decide(&mid, "submit", submission)?;
    decide(&mid, "resume", json!({}))?;
    v::drive();
    tick()?;
    let latest = status(&mid)?;
    assert_ne!(
        latest["submission"]["version"],
        first["submission"]["version"]
    );
    assert_eq!(latest["verification"]["attempt"], "");
    assert_eq!(
        latest["verification"]["history"][0]["ticket"]["submission"],
        first["submission"]
    );
    assert!(latest["reviewer"].is_null());
    assert!(decide(&mid, "pickup", json!({})).is_err());
    Ok(())
}

// Normal verdict and normal end of turn, but lose a receipt before tick.
fn interrupted(
    outcome: &str,
    external: bool,
    fixes: u64,
) -> Result<(Value, PathBuf, Vec<u8>, Value)> {
    let mut q = request()?;
    if external {
        q["owner"] = json!("external");
    }
    q["maxFixes"] = json!(fixes);
    let mid = staged(q)?;
    interrupt_after(&mid, outcome)
}

fn interrupt_after(mid: &str, outcome: &str) -> Result<(Value, PathBuf, Vec<u8>, Value)> {
    let path = sample(&mid, false)?;
    let mut reviewer = claim("review")?;
    let ctx = agent::tool(&reviewer, "forge_mission_context", &id(), &json!({}))?;
    let checks = json!([{"criterion":ctx["criteria"][0],"status":outcome,
        "actual":"核对原版输入边界","evidence":"逐项实测"}]);
    agent::tool(&reviewer, "forge_verdict", &id(), &json!({"checks":checks}))?;
    reviewer.status = "done".into();
    store::save(&store::db()?, &mut reviewer)?;
    let bytes = fs::read(&path)?;
    fs::remove_file(&path)?;
    tick()?;
    let s = status(&mid)?;
    assert_eq!(s["phase"], "blocked");
    assert_eq!(s["verification"]["state"], "unavailable");
    assert_eq!(s["reviewer"]["id"], reviewer.id);
    assert_eq!(s["verification"]["attempt"], ctx["verification"]["attempt"]);
    Ok((s, path, bytes, checks))
}

fn resume_request(s: &Value) -> Value {
    json!({"cmd":"mission","action":"reverify","id":s["id"],"epoch":s["epoch"],"op":id(),
        "seq":s["candidate"]["seq"],"attempt":s["verification"]["attempt"],"confirm":true})
}

fn event_count(mid: &str, name: &str) -> Result<i64> {
    Ok(store::db()?.query_row(
        "SELECT count(*) FROM mission_log WHERE mission=? AND json_extract(body,'$.event')=?",
        params![mid, name],
        |r| r.get(0),
    )?)
}

#[test]
fn restored_limit_still_requires_explicit_rework_once() -> Result<()> {
    let mut req = request()?;
    req["maxFixes"] = json!(4);
    let mid = staged(req)?;
    for n in 1..=3 {
        sample(&mid, false)?;
        report(claim("review")?, "blocked", "请决定", "暂缺依据")?;
        let s = status(&mid)?;
        assert_eq!(s["questions"], n);
        decide(
            &mid,
            "advise",
            json!({"seq":s["help"]["seq"],"text":"检查输入边界"}),
        )?;
        finish_lead(claim("lead")?)?;
    }
    let (s, path, bytes, checks) = interrupt_after(&mid, "blocked")?;
    fs::write(path, bytes)?;
    let request = resume_request(&s);
    let receipt = execute(&request)?;
    tick()?;
    assert_eq!(execute(&request)?, receipt);
    let stop = status(&mid)?;
    assert_eq!(stop["phase"], "blocked");
    assert_eq!(stop["questions"], 3);
    assert_eq!(stop["fixes"], 3);
    assert!(stop["questionStop"].is_object() && stop["help"].is_null());
    assert!(execute(&resume_request(&stop)).is_err());
    let op = json!({"cmd":"mission","id":mid,"op":id(),"epoch":stop["epoch"],
        "action":"rework","text":"沿用原版输入，补测边界"});
    let result = execute(&op)?;
    assert_eq!(result["fixes"], 4);
    assert_eq!(execute(&op)?, result);
    let lead = claim("lead")?;
    let context = agent::tool(&lead, "forge_mission_context", &id(), &json!({}))?;
    assert_eq!(context["reviewFeedback"]["checks"], checks);
    assert_eq!(context["questionsRemaining"], 0);
    assert_eq!(event_count(&mid, "review_report")?, 4);
    Ok(())
}

#[test]
fn restored_review_keeps_external_approval_and_is_idempotent() -> Result<()> {
    for external in [true, false] {
        let (s, path, bytes, checks) = interrupted("pass", external, 0)?;
        let mid = text(&s, "id");
        let mut q = resume_request(&s);
        if external {
            let binding = decide(mid, "bind", json!({}))?;
            q = resume_request(&status(mid)?);
            q["token"] = json!(id());
            assert!(execute(&q).is_err());
            q["token"] = binding["token"].clone();
        }
        fs::write(&path, &bytes)?;
        assert!(text(&status(mid)?["verification"], "summary").contains("接续原审查"));
        let r = execute(&q)?;
        tick()?;
        assert_eq!(execute(&q)?, r);
        assert!(execute(&resume_request(&s)).is_err());
        let now = status(mid)?;
        assert_eq!(now["reviewer"]["id"], s["reviewer"]["id"]);
        assert_eq!(now["verification"]["attempt"], q["attempt"]);
        assert_eq!(now["lead"]["rev"], 1);
        assert_eq!(now["fixes"], 0);
        assert_eq!(now["questions"], 0);
        assert_eq!(event_count(mid, "review_report")?, 1);
        assert_eq!(event_count(mid, "reviewing")?, 1);
        assert_eq!(event_count(mid, "verification.interrupted")?, 1);
        assert_eq!(event_count(mid, "verification.recovered")?, 1);
        if external {
            assert_eq!(now["phase"], "ready");
            let preview = decide(mid, "pickup", json!({"token":q["token"]}))?;
            assert_eq!(preview["phase"], "ready");
            assert_eq!(preview["candidate"]["approval"], 0);
            assert_eq!(event_count(mid, "delivered")?, 0);
            assert!(execute(&resume_request(&now)).is_err());
            assert!(
                decide(
                    mid,
                    "approve",
                    json!({"seq":q["seq"],"confirm":true,
                "token":q["token"],"checks":[]})
                )
                .is_err()
            );
            let approval =
                json!({"seq":q["seq"],"confirm":true,"checks":checks,"token":q["token"]});
            decide(mid, "approve", approval.clone())?;
            assert!(decide(mid, "approve", approval).is_err());
        }
        assert_eq!(decide(mid, "pickup", json!({}))?["phase"], "delivered");
        assert_eq!(event_count(mid, "delivered")?, 1);
    }
    Ok(())
}

#[test]
fn new_attempt_after_ready_never_reuses_a_late_report_or_receipt() -> Result<()> {
    let mut req = request()?;
    req["owner"] = json!("external");
    let mid = staged(req)?;
    let path = sample(&mid, false)?;
    let checks = report(claim("review")?, "pass", "通过", "核实旧版")?;
    let ready = status(&mid)?;
    let q = resume_request(&ready);
    assert!(execute(&q).is_err());
    let bytes = fs::read(&path)?;
    fs::remove_file(&path)?;
    let next = execute(&q)?;
    assert_ne!(next["attempt"], q["attempt"]);
    fs::write(path, bytes)?;
    tick()?;
    assert_eq!(status(&mid)?["phase"], "verifying");
    assert!(status(&mid)?["checks"].is_null());
    sample(&mid, false)?;
    let now = status(&mid)?;
    assert_eq!(now["phase"], "reviewing");
    assert_ne!(ready["reviewer"]["id"], now["reviewer"]["id"]);
    assert!(
        decide(
            &mid,
            "approve",
            json!({"seq":q["seq"],"confirm":true,"checks":checks})
        )
        .is_err()
    );
    assert_eq!(event_count(&mid, "delivered")?, 0);
    report(claim("review")?, "pass", "通过", "新凭据")?;
    assert_eq!(status(&mid)?["phase"], "ready");
    assert_eq!(event_count(&mid, "review_report")?, 2);
    assert_eq!(event_count(&mid, "verification.recovered")?, 0);
    Ok(())
}

#[test]
fn restored_negative_report_preserves_extension_advice_and_repair() -> Result<()> {
    for (outcome, fixes) in [("fail", 0), ("blocked", 1), ("fail", 1)] {
        let (s, path, bytes, checks) = interrupted(outcome, false, fixes)?;
        let mid = text(&s, "id");
        let q = resume_request(&s);
        fs::write(path, bytes)?;
        let r = execute(&q)?;
        tick()?;
        let now = status(mid)?;
        assert_eq!(execute(&q)?, r);
        assert!(execute(&resume_request(&now)).is_err());
        assert_eq!(event_count(mid, "review_report")?, 1);
        assert_eq!(event_count(mid, "reviewing")?, 1);
        assert_eq!(now["questions"], if outcome == "blocked" { 1 } else { 0 });
        if outcome == "blocked" || fixes == 0 {
            assert_eq!(now["fixes"], 0);
            assert_eq!(now["phase"], "blocked");
            let mut action = if fixes == 0 {
                extend(&now, 1)
            } else {
                json!({"cmd":"mission","action":"advise","id":mid,"op":id(),
                    "epoch":now["epoch"],"seq":now["help"]["seq"],"text":"检查原输入"})
            };
            let once = execute(&action)?;
            assert_eq!(execute(&action)?, once);
            action["op"] = json!(id());
            assert!(execute(&action).is_err());
        }
        let repair = claim("lead")?;
        assert_eq!(repair.rev, 2);
        assert_eq!(status(mid)?["fixes"], 1);
        let ctx = agent::tool(&repair, "forge_mission_context", &id(), &json!({}))?;
        assert_eq!(ctx["reviewFeedback"]["work"], s["reviewer"]["id"]);
        assert_eq!(ctx["reviewFeedback"]["checks"], checks);
        assert_eq!(event_count(mid, "delivered")?, 0);
    }
    Ok(())
}

#[test]
fn no_inheritance_from_missing_or_altered_receipt_report_or_turn() -> Result<()> {
    let (s, path, bytes, _) = interrupted("pass", false, 0)?;
    let mid = text(&s, "id");
    let q = resume_request(&s);
    assert!(execute(&q).is_err());
    fs::write(&path, [&bytes[..], b"\n"].concat())?;
    assert!(execute(&q).is_err());
    fs::write(&path, &bytes)?;
    decide(mid, "pause", json!({}))?;
    assert!(execute(&resume_request(&status(mid)?)).is_err());
    decide(mid, "resume", json!({}))?;
    assert!(execute(&q).is_err());
    let q = resume_request(&status(mid)?);
    let mut wrong = q.clone();
    wrong["attempt"] = json!(id());
    assert!(execute(&wrong).is_err());
    decide(mid, "cancel", json!({}))?;
    assert!(execute(&q).is_err());
    assert_eq!(event_count(mid, "delivered")?, 0);
    for sql in [
        "UPDATE works SET body=json_set(body,'$.instance','other') WHERE json_extract(body,'$.duty')='review'",
        "UPDATE mission_log SET body=json_set(body,'$.data.seq',-1) WHERE json_extract(body,'$.event')='review_report'",
        "DELETE FROM mission_log WHERE json_extract(body,'$.event')='review_report'",
        "DELETE FROM mission_log WHERE json_extract(body,'$.event')='verification.read'",
        "UPDATE mission_log SET body=json_set(body,'$.event','blocked') WHERE json_extract(body,'$.event')='verification.interrupted'",
    ] {
        let (s, path, bytes, _) = interrupted("pass", false, 0)?;
        fs::write(path, bytes)?;
        assert!(store::db()?.execute(sql, [])? > 0);
        assert!(execute(&resume_request(&s)).is_err());
        assert_eq!(event_count(text(&s, "id"), "delivered")?, 0);
    }
    Ok(())
}

#[test]
fn machine_success_cannot_override_a_real_rejection() -> Result<()> {
    let mid = staged(request()?)?;
    sample(&mid, false)?;
    let before = status(&mid)?;
    report(claim("review")?, "fail", "未覆盖实际入口", "未实测")?;
    let repair = claim("lead")?;
    let feedback = agent::tool(&repair, "forge_mission_context", &id(), &json!({}))?;
    assert!(feedback.get("verificationFeedback").is_none());
    assert_eq!(feedback["reviewFeedback"]["work"], before["reviewer"]["id"]);
    finish_lead(repair)?;
    sample(&mid, false)?;
    let reviewer = claim("review")?;
    assert_ne!(before["reviewer"]["id"], reviewer.id);
    report(reviewer, "pass", "通过", "已实测")?;
    assert_eq!(decide(&mid, "pickup", json!({}))?["phase"], "delivered");
    Ok(())
}
