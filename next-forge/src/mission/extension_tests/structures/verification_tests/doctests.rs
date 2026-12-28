//! Isolated rustdoc protocol fixtures; no failing example in the real crate.
use super::*;

const CASE: &str = r"src\lib.rs - total (line 4)";
const SOURCE: &str = "/// Example\n///\n/// Result\n/// ```\n/// assert_eq!(next_forge::total(), 11);\n/// ```\npub fn total() -> i32 {2}\n";

fn log(failed: bool) -> String {
    let suites = suite_log();
    let (before, _) = suites.split_once("Doc-tests next_forge").unwrap();
    let mut s = format!("{before}   Doc-tests next_forge\n\nrunning 1 test\ntest {CASE} ... ");
    if failed {
        s.push_str(&format!("FAILED\n\nfailures:\n\n---- {CASE} stdout ----\nTest executable failed (exit code: 101).\n\nstderr:\nthread 'main' panicked at src\\lib.rs:5:1:\nassertion `left == right` failed\n  left: 2\n right: 11\n\nfailures:\n    {CASE}\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out;\n\nerror: doctest failed, to rerun pass `--doc`\n"));
    } else {
        s.push_str("ok\ntest result: ok. 1 passed; 0 failed; 0 ignored;\n")
    }
    s
}

fn stage(fixes: u64) -> Result<String> {
    let mut q = request()?;
    q["structure"] = json!("small");
    q["maxFixes"] = json!(fixes);
    fs::write(
        PathBuf::from(text(&q, "project")).join("next-forge/src/lib.rs"),
        SOURCE,
    )?;
    staged(q)
}

#[test]
fn rustdoc_failure_reaches_inspection_repair_and_fresh_review() -> Result<()> {
    let mid = stage(1)?;
    let first = status(&mid)?;
    sample_log(&mid, true, &log(true))?;
    let fail = status(&mid)?;
    assert_eq!(fail["fixes"], 1);
    assert!(fail["reviewer"].is_null());
    let inspector = claim("inspector")?;
    let ctx = agent::tool(&inspector, "forge_mission_context", &id(), &json!({}))?;
    let fact = &ctx["verificationFeedback"];
    assert_eq!(fact["attempt"], first["verification"]["attempt"]);
    assert_eq!(fact["digest"], first["candidate"]["digest"]);
    for piece in [
        "Doc-tests next_forge",
        CASE,
        "assertion",
        "left: 2",
        "right: 11",
    ] {
        assert!(text(fact, "facts").contains(piece), "{fact}");
    }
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
        "decision":"核查示例","nextAction":"修正合计"}),
    )?;
    fs::write(
        PathBuf::from(&w.path).join("next-forge/src/lib.rs"),
        SOURCE.replace("{2}", "{11}"),
    )?;
    finish_lead(w)?;
    sample_log(&mid, false, &log(false))?;
    report(claim("review")?, "pass", "结果一致", "核对示例与实现")?;
    let end = decide(&mid, "pickup", json!({}))?;
    assert_eq!(end["phase"], "delivered");
    assert_ne!(end["verification"]["attempt"], fact["attempt"]);
    assert_ne!(end["candidate"]["digest"], fact["digest"]);
    assert_eq!(end["questions"], 0);
    assert_eq!(end["fixes"], 1);
    assert_eq!(event_count(&mid, "review_report")?, 1);
    Ok(())
}
#[test]
fn rustdoc_failure_without_budget_stops_without_review() -> Result<()> {
    let mid = stage(0)?;
    sample_log(&mid, true, &log(true))?;
    let s = status(&mid)?;
    assert_eq!(s["phase"], "blocked");
    assert_eq!(s["verification"]["state"], "failed");
    assert!(text(&s, "reason").contains("耗尽"));
    assert!(s["reviewer"].is_null());
    assert!(engine::next_on(&mut store::db()?)?.is_none());
    Ok(())
}
#[test]
fn rustdoc_needs_matching_suite_result_and_non_infrastructure_failure() -> Result<()> {
    let failure = log(true);
    for bad in [
        failure.replace("test result: FAILED.", "test result: unavailable."),
        failure.replace(
            "test result: FAILED.",
            "Running tests/another.rs\ntest result: FAILED.",
        ),
        failure.replace("1 failed;", "2 failed;"),
        failure.replace(" ... FAILED", " ... ignored"),
        failure.replace("error: doctest failed", "error: test failed"),
        failure.replace(
            "Test executable failed",
            "error: couldn't read shared input\nTest executable failed",
        ),
        failure.replace(
            "Test executable failed",
            "error: linker `link.exe` not found\nTest executable failed",
        ),
        failure.replace(CASE, "some unrelated output"),
    ] {
        let mid = stage(1)?;
        sample_log(&mid, true, &bad)?;
        let s = status(&mid)?;
        assert_eq!(s["verification"]["state"], "unavailable");
        assert_eq!(s["fixes"], 0);
        assert!(s["reviewer"].is_null());
    }
    Ok(())
}
