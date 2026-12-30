//! Opt-in synthetic QA only. The launcher's process environment, never a
//! mission, selects the interpreter, the source roots and the entry hashes.
use super::*;
use std::path::Path;

pub(super) const PLAN: &str = "desk-check-v1";
pub(super) const RUNNER: &str = include_str!("../../../qa/verification/desk.py");
pub(super) const TEMPLATE: &str = include_str!("../../../qa/resume_study/seed/check.py");
const LIFE: &str = r"next-native-isolated\qa\test_lifecycle.py";
const CHECKS: &str = "desk-check:unittest:nonempty:ok:managed-cleanup:v1";

pub(super) fn select(q: &Value) -> Result<Value> {
    ensure!(
        q["mode"] == "copy"
            && q["structure"] == "team"
            && q["confirm"] == true
            && q["review"] == true
            && q.get("labSeed").is_none()
            && q.get("solo").is_none(),
        "desk-check-v1 仅限本轮受管合成副本、显式确认和独立终审"
    );
    let project = Path::new(text(q, "project"));
    host::plain(project, true)?;
    Ok(installation(project)?.0)
}

pub(super) fn installation(project: &Path) -> Result<(Value, Value)> {
    let request = env::var("NEXT_FORGE_DESK_CHECK").context("未获受管合成工程授权")?;
    let auth: Value = serde_json::from_str(&request)?;
    let run = text(&auth, "run");
    ensure!(
        valid_id(run)
            && env::var_os("NEXT_FORGE_HOME").is_some()
            && env::var_os("NEXT_FORGE_CODEX").is_some(),
        "缺少隔离主机"
    );
    let home = root();
    let output = home.parent().context("缺少受管目录")?;
    let work = output.join(format!(".next-work-{run}"));
    let exe = env::current_exe()?;
    host::plain(&home, true)?;
    host::plain(&work, true)?;
    host::plain(project, true)?;
    ensure!(
        home == output.join("home")
            && exe.canonicalize()?.parent() == Some(work.canonicalize()?.as_path())
            && project.canonicalize()?.parent() == Some(work.canonicalize()?.as_path()),
        "本轮运行目录与合成副本不一致"
    );
    let read = |name: &str| -> Result<Value> {
        Ok(serde_json::from_slice(&host::read(
            &output.join(name),
            1 << 20,
        )?)?)
    };
    let owner = read(&format!(".next-test-{run}.json"))?;
    let status = read(&format!("status-{run}.json"))?;
    ensure!(
        owner["schema"] == "next-qa/v1"
            && owner["suite"] == "forge-real-team"
            && owner["kind"] == "scratch"
            && owner["id"] == run
            && owner["output"] == json!(output)
            && status["id"] == run
            && status["outcome"] == "running",
        "受管运行已结束或归属不符"
    );
    let allowed = auth["projects"]
        .as_array()
        .context("未指定本轮合成副本")?
        .iter()
        .find(|p| text(p, "path") == project.to_string_lossy())
        .context("工程不在本轮复验授权名单")?;
    let entry = hash(host::read(&project.join("check.py"), 64 << 10)?);
    let life = hash(host::read(&project.join(LIFE), 1 << 20)?);
    ensure!(
        allowed["entry"] == entry && allowed["lifecycle"] == life && life == hash(host::LIFE),
        "原受管入口与授权摘要不符"
    );

    let python = Path::new(text(&auth, "python"));
    let sandbox = codex()?;
    for tool in [python, sandbox.as_path()] {
        host::plain(tool, false)?;
        host::local(tool, &work)?;
    }
    ensure!(
        python
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("python.exe"))
            && sandbox
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case("codex.exe"))
            && auth["pythonSha256"] == hash(host::read(python, 64 << 20)?),
        "受管解释器或沙箱不匹配"
    );
    let build = read("build.json")?;
    let system = PathBuf::from(env::var_os("SystemRoot").context("缺少系统目录")?);
    host::plain(&system, true)?;
    let config = json!({"system":{"SystemRoot":system},"tools":{
        "python":{"path":python,"sha256":auth["pythonSha256"]},
        "sandbox":{"path":sandbox,"sha256":build["engine"]}}});
    let mut plan = json!({"id":PLAN,"version":1,"configuration":hash(json!([run,allowed,config]).to_string()),
        "entry":entry,"lifecycle":life,"runner":hash(RUNNER),"requiredChecks":hash([TEMPLATE,CHECKS].concat()),
        "suite":"python -B check.py","tools":config["tools"]});
    if allowed["auditReplay"] == true {
        plan["auditReplay"] = json!(true);
    }
    Ok((plan, config))
}

pub(super) fn inputs(plan: &Value, files: &Value) -> Result<()> {
    let map = files.as_object().context("候选清单损坏")?;
    ensure!(
        map.len() <= 256
            && files["check.py"] == plan["entry"]
            && files[LIFE] == plan["lifecycle"]
            && files["verify.py"].is_string()
            && plan["lifecycle"] == hash(host::LIFE),
        "受管入口、生命周期或验证脚本与原题不匹配"
    );
    for name in map.keys() {
        let rel = scope::relative(name).context("非安全的复验路径")?;
        ensure!(
            name == LIFE
                || (!rel.contains('/')
                    && [".py", ".txt", ".md", ".json", ".csv"]
                        .iter()
                        .any(|s| rel.ends_with(s))),
            "合成题不允许额外目录或可执行文件"
        );
    }
    Ok(())
}

// A nonzero exit, a missing suite or an uncertain cleanup is not evidence of
// a defect. Block as unverified and preserve the independent repair budget.
fn passed(log: &[u8]) -> Result<u64> {
    let text = String::from_utf8_lossy(log);
    let count = Regex::new(r"(?m)^Ran ([1-9][0-9]*) tests? in [0-9.]+s\r?$")?
        .captures(&text)
        .context("缺少非空 unittest 记录")?[1]
        .parse()?;
    ensure!(
        text.trim_end().lines().last() == Some("OK") && !text.contains("FAILED ("),
        "受管检查没有完整通过证据"
    );
    Ok(count)
}

pub(super) fn audit(
    ticket: &Value,
    base: &Path,
    run: &Value,
    exit: i32,
    stamp: String,
) -> Result<Value> {
    let plan = &ticket["plan"];
    let attempt = text(ticket, "attempt");
    let outer = text(run, "outer");
    let suite = text(run, "run");
    let (files, manifest) = evidence::document(&base.join("tested.json"))?;
    ensure!(
        exit == 0
            && hash(files.to_string()) == ticket["digest"]
            && run["before"] == ticket["digest"]
            && run["after"] == ticket["digest"]
            && run["entry"] == "check.py"
            && run["command"] == json!([plan["tools"]["python"]["path"], "-B", "verify.py"])
            && run["sandbox"] == plan["tools"]["sandbox"]["sha256"],
        "复验未通过或对象不符"
    );
    inputs(plan, &files)?;
    let copy = evidence::receipts(base, outer, "copy", "passed", attempt)?;
    let out = base.join("suite");
    let (owner, o) = evidence::document(&out.join(format!(".next-test-{suite}.json")))?;
    let (status, s) = evidence::document(&out.join(format!("status-{suite}.json")))?;
    let (cleanup, d) = evidence::document(&out.join(format!("cleanup-{suite}.json")))?;
    let inner = Path::new(text(&owner, "output"));
    let expected = base
        .join("copy")
        .join(format!(".next-work-{outer}"))
        .join("p")
        .join("target");
    let path = expected.to_string_lossy();
    ensure!(
        inner
            .parent()
            .is_some_and(|p| p == expected || p == Path::new(path.trim_start_matches(r"\\?\")))
            && inner
                .file_name()
                .is_some_and(|s| Regex::new("^c[0-9a-f]{7}$")
                    .unwrap()
                    .is_match(&s.to_string_lossy()))
            && owner["schema"] == "next-qa/v1"
            && owner["suite"] == "desk-check"
            && owner["kind"] == "scratch"
            && owner["id"] == suite
            && owner["workId"].is_array()
            && status["id"] == suite
            && status["outcome"] == "passed"
            && cleanup["id"] == suite
            && cleanup["outcome"] == "passed"
            && cleanup["cleanup"] == "done"
            && cleanup["retained"].as_array().is_some_and(Vec::is_empty),
        "内层运行身份或清理收据不完整"
    );
    let log = host::read(&out.join("verify.log"), 4 << 20)?;
    let n = passed(&log)?;
    let trace = host::read(&base.join("copy").join("desk.log"), 4 << 20)?;
    Ok(
        json!({"state":"passed","exit":exit,"reason":format!("受管 check.py 已通过 {n} 项，副本与受检版本一致，内外两层已清理"),
        "checks":{"confirmed":n,"sha256":plan["requiredChecks"]},"run":suite,"copy":copy,
        "suite":{"id":suite,"cleanup":"done","outcome":"passed","ownerSha256":o,"statusSha256":s,
            "cleanupSha256":d,"finishedNs":cleanup["finishedNs"]},
        "stampSha256":stamp,"manifestSha256":manifest,"logSha256":hash(log),"driverSha256":hash(trace),
        "candidateDigest":ticket["digest"],"sandboxSha256":run["sandbox"]}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desk_is_opt_in_scoped_to_qa_and_requires_the_original_entry() -> Result<()> {
        for q in [
            json!({"mode":"lab","structure":"team","review":true,"confirm":true}),
            json!({"mode":"copy","structure":"small","review":true,"confirm":true}),
            json!({"mode":"copy","structure":"team","review":false,"confirm":true}),
            json!({"mode":"copy","structure":"team","review":true,"confirm":false}),
        ] {
            assert!(select(&q).is_err());
        }
        let plan = json!({"entry":"a","lifecycle":hash(host::LIFE)});
        let mut files = json!({"check.py":"a","verify.py":"b",(LIFE):hash(host::LIFE)});
        inputs(&plan, &files)?;
        files["check.py"] = json!("changed");
        assert!(inputs(&plan, &files).is_err());
        files["check.py"] = json!("a");
        files["python.exe"] = json!("injected");
        assert!(inputs(&plan, &files).is_err());
        assert_eq!(passed(b"...\r\nRan 3 tests in 0.020s\r\n\r\nOK\r\n")?, 3);
        for bad in [
            "OK",
            "Ran 0 tests in 0.0s\nOK",
            "Ran 5 tests in 0.5s\nFAILED (errors=1)",
        ] {
            assert!(passed(bad.as_bytes()).is_err());
        }
        Ok(())
    }
}
