//! A decision is a consequence of a *completed* review. Never infer a
//! controller's instructions from prose, tool delivery, or the passage of time.
use super::*;

pub(super) const MAX_QUESTIONS: u64 = 3;

// Separate from the bounded mail window. At most one decision per rejected
// candidate, including the initial candidate before any repair.
pub(super) fn decisions(c: &Connection, m: &Mission) -> Result<Vec<Value>> {
    let mut st = c.prepare(
        "SELECT body FROM mission_log WHERE mission=?
         AND json_extract(body,'$.event')='review_decision' ORDER BY seq DESC LIMIT ?",
    )?;
    let mut rows = st.query(params![m.id, MAX_FIXES + 1])?;
    let mut out = vec![];
    while let Some(row) = rows.next()? {
        let mut event: Value = serde_json::from_str(&row.get::<_, String>(0)?)?;
        out.push(event["data"].take());
    }
    out.reverse();
    Ok(out)
}

pub(super) fn pending(c: &Connection, m: &Mission, w: &Work) -> Result<Value> {
    if !m.needs_answer || matches!(m.phase.as_str(), "delivered" | "cancelled") {
        return Ok(Value::Null);
    }
    let review = !m.reviewer.is_empty();
    let blocker = if m.phase == "blocked" || (m.phase == "paused" && m.parked == "blocked") {
        flow::retry_blocker(c, m, w)?
    } else {
        Value::Null
    };
    let ready = m.phase == "blocked"
        && blocker.is_null()
        && !m.supervision.as_ref().is_some_and(|s| s.decision_blocked())
        && if review {
            w.status == "review" && m.fixes < m.limit
        } else {
            matches!(w.status.as_str(), "done" | "stopped" | "failed")
        };
    let mut help = json!({
        "id":m.questions, "owner":m.owner, "kind":if review {"review"} else {"lead"},
        "action":if review {"advise"} else {"answer"}, "canAnswer":ready,
        "request":m.reason,"lead":w.id,"rev":w.rev,"seq":w.candidate_seq,
        "remaining":m.limit.saturating_sub(m.fixes),"cost":u64::from(review),
        "questionsRemaining":MAX_QUESTIONS.saturating_sub(m.questions),"blocker":blocker,
        "attempt":clip(if w.reply.is_empty() {&w.plan} else {&w.reply}, 2048)
    });
    if supervision::inspection_decision(c, m)? {
        help["source"] = json!("supervision");
    }
    Ok(help)
}

// Only the local operator can attest to the files after a failed scan.
// Keep that attestation distinct from both the model's work and the
// controller decision. A new epoch invalidates any pre-check answer.
fn failure(c: &Connection, m: &Mission, w: &Work) -> Result<i64> {
    ensure!(
        m.phase == "blocked"
            && m.reviewer.is_empty()
            && w.id == m.lead
            && w.mission == m.id
            && w.duty == "lead"
            && matches!(w.status.as_str(), "done" | "failed" | "stopped")
            && !interruption::needs_check(c, w)?
            && w.candidate_seq == 0,
        "仅能核查已停止且尚未封存的负责人副本，结果未知须先核查工作"
    );
    workspace::unchecked_failure(c, w)?.context("本轮没有待核查的文件计量失败")
}

pub(super) fn check_copy(c: &Connection, m: &Mission) -> Result<Value> {
    let w = store::load(c, &m.lead)?;
    let seq = failure(c, m, &w)?;
    let mut proof = workspace::inspect_copy(c, &w)?;
    proof["epoch"] = json!(m.epoch);
    proof["work"] = json!(w.id);
    proof["rev"] = json!(w.rev);
    proof["path"] = json!(w.path);
    proof["failure"] = json!(seq);
    proof["check"] = json!(hash(json!([m.id, proof]).to_string()));
    Ok(proof)
}

pub(super) fn confirm_copy(
    c: &Connection,
    m: &mut Mission,
    w: &Work,
    q: &Value,
    proof: &Value,
) -> Result<()> {
    ensure!(
        q.get("token").is_none()
            && q["id"] == m.id
            && q["confirm"] == true
            && q["epoch"] == m.epoch
            && q.as_object().is_some_and(|o| o.keys().all(|k| matches!(
                k.as_str(),
                "cmd" | "action" | "id" | "op" | "text" | "epoch" | "check" | "confirm"
            )))
            && proof["epoch"] == m.epoch
            && proof["work"] == w.id
            && proof["rev"] == w.rev
            && proof["path"] == w.path
            && proof["failure"] == failure(c, m, w)?
            && required(q, "check", 64)? == proof["check"],
        "请重新核查副本和决定版，使用原核查码明确确认"
    );
    let mut data = proof.clone();
    data["reason"] = json!(required(q, "text", 4096)?);
    data["op"] = q["op"].clone();
    store::record(c, w, "files.checked", data.clone())?;
    m.epoch += 1;
    log(c, m, "copy_checked", data)
}

// Inspect the copy in a read snapshot, before taking the SQLite writer.
// A lead can ask before any candidate exists, or before the first peer file.
pub(super) fn prepare(c: &Connection, m: &Mission, q: &Value) -> Result<Value> {
    let w = store::load(c, &m.lead)?;
    validate(c, m, &w, q)?;
    scan(c, m, &w, q["action"] == "rework")
}

pub(super) fn validate(c: &Connection, m: &Mission, w: &Work, q: &Value) -> Result<()> {
    ensure!(
        q["epoch"] == m.epoch
            && q["id"] == m.id
            && w.id == m.lead
            && w.mission == m.id
            && w.duty == "lead",
        "委托授权或版本已变化，请重新读取"
    );
    required(q, "text", 8192)?;
    if q["action"] == "answer" {
        ensure!(
            m.needs_answer
                && m.phase == "blocked"
                && m.reviewer.is_empty()
                && !m.supervision.as_ref().is_some_and(|s| s.decision_blocked())
                && matches!(w.status.as_str(), "done" | "stopped" | "failed")
                && q.as_object().is_some_and(|o| o.keys().all(|k| matches!(
                    k.as_str(),
                    "cmd" | "action" | "id" | "op" | "token" | "epoch" | "text"
                ))),
            "当前没有可答复的问题，结果未知的轮次请先核查"
        );
    } else {
        ensure!(
            q["action"] == "rework"
                && matches!(m.phase.as_str(), "ready" | "blocked")
                && !m.needs_answer,
            "未到退修阶段"
        );
        ensure!(m.fixes < m.limit, "{}", extension::EXHAUSTED);
    }
    let blocker = flow::retry_blocker(c, m, w)?;
    ensure!(blocker.is_null(), "{}", text(&blocker, "reason"));
    if !m.question_stop.is_null() {
        ensure!(m.question_stop["rev"] == w.rev, "超限记录与工作轮次不符");
        if m.question_stop["seq"].is_i64() {
            extension::verify_limit(c, m, w)?;
            ensure!(flow::packet(c, m, w)?["ready"] == true, "原候选已失效");
        } else {
            ensure!(m.question_stop["work"] == w.id, "超限记录与负责人不符");
        }
    }
    Ok(())
}

pub(super) fn scan(c: &Connection, m: &Mission, w: &Work, repair: bool) -> Result<Value> {
    // An ordinary rework may have to recover a failure before the first
    // workspace was even created. No decision about saved work exists then.
    let mut proof = if repair
        && m.question_stop.is_null()
        && w.status == "failed"
        && !w.sent
        && w.digest.is_empty()
        && input_digest(c, m, w)?.is_none()
        && !w.dir().join("base.json").exists()
        && !PathBuf::from(&w.path).exists()
    {
        workspace::ensure_unbound(c, w)?;
        json!({"digest":""})
    } else {
        workspace::resume_proof(c, w)?
    };
    if !m.verification.is_null() && (!m.verdict.is_null() || m.phase == "ready") {
        proof["reviewPacket"] = flow::packet(c, m, w)?;
    }
    proof["serial"] = json!(m.serial);
    proof["work"] = json!(hash(serde_json::to_vec(w)?));
    Ok(proof)
}

pub(super) fn recheck<'a>(
    c: &Connection,
    m: &Mission,
    w: &Work,
    proof: &'a Value,
) -> Result<&'a str> {
    ensure!(
        proof["serial"] == m.serial && proof["work"] == hash(serde_json::to_vec(w)?),
        "核验期间委托或负责人工作已变化，请重新读取"
    );
    if !m.verification.is_null() && (!m.verdict.is_null() || m.phase == "ready") {
        verification::consume(c, m, w, &proof["reviewPacket"])?;
    }
    if m.question_stop["seq"].is_i64() {
        extension::verify_limit(c, m, w)?;
        clearance::recheck_basis(c, w, &m.basis)?;
        peer::verify_attached(m, w)?;
    } else if !m.submission.is_null() {
        peer::read_text(m)?;
    }
    let digest = proof["digest"].as_str().context("未核验施工副本")?;
    if !digest.is_empty() {
        workspace::pin_resume_base(c, w, proof)?;
    }
    Ok(digest)
}

// The receipt, complete decision and follow commit together. Keep an explicit
// revision pin so a flood of messages cannot displace the decision.
pub(super) fn decision(
    c: &Connection,
    m: &Mission,
    w: &Work,
    q: &Value,
    origin: &str,
    digest: &str,
) -> Result<Value> {
    let mut data = json!({
        "from":origin,"action":q["action"],"op":q["op"],
        "epoch":m.epoch,"seq":w.candidate_seq,"rev":w.rev+1,
        "digest":digest,"submissionVersion":m.submission["version"],"submissionSha256":m.submission["sha256"],
        "question":m.reason,"text":required(q,"text",8192)?
    });
    if q["action"] == "rework" {
        // A failed start did not deliver the instruction. Retain it separately
        // from mail, only while the original decision still applies. Replacing
        // the attachment invalidates controller_answer, never the input pin.
        if interruption::execution(c, w)? == Some(interruption::Execution::NotStarted)
            && m.controller_answer["rev"] == w.rev
        {
            let mut prior = m.controller_answer.clone();
            let mut previous = prior
                .as_object_mut()
                .context("主控决定格式无效")?
                .remove("previous")
                .unwrap_or_else(|| json!([]));
            previous
                .as_array_mut()
                .context("主控决定历史格式无效")?
                .push(prior);
            data["previous"] = previous;
        }
        if !m.question_stop.is_null() {
            data["question"] = m.question_stop["text"].clone();
            data["stop"] = m.question_stop.clone();
        }
        log(c, m, "rework_decision", data.clone())?;
    } else {
        data["request"] = json!(m.questions);
        if supervision::inspection_decision(c, m)? {
            data["source"] = json!("supervision");
        }
        log(c, m, "answer", data.clone())?;
    }
    Ok(data)
}

// A recovery scan records what was present at restart. If no turn ran it
// cannot supersede the work that was actually queued, even after submit.
pub(crate) fn unstarted_input(c: &Connection, w: &Work) -> Result<Option<String>> {
    if interruption::execution(c, w)? != Some(interruption::Execution::NotStarted) {
        return Ok(None);
    }
    let m = load(c, &w.mission)?;
    if let Some(digest) = input_digest(c, &m, w)? {
        return Ok(Some(digest));
    }
    workspace::initial_input(c, w)
}

fn input_digest(c: &Connection, m: &Mission, w: &Work) -> Result<Option<String>> {
    if w.rev < 2 {
        return Ok(None);
    }
    ensure!(m.lead == w.id && w.mission == m.id, "接续记录与负责人不符");
    let pin: Option<String> = c
        .query_row(
            "SELECT json_extract(body,'$.inputDigest') FROM events
         WHERE work=? AND rev=? AND kind='work.follow' ORDER BY seq LIMIT 1",
            params![w.id, w.rev],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let decision = &m.controller_answer;
    let digest = text(decision, "digest");
    if decision["rev"] == w.rev && !digest.is_empty() {
        ensure!(
            pin.as_deref().is_none_or(|p| p == digest),
            "主控决定与本轮接续成果不符"
        );
        return Ok(Some(digest.to_owned()));
    }
    if let Some(pin) = pin {
        return Ok((!pin.is_empty()).then_some(pin));
    }
    // Older queued rounds lack inputDigest. Use only the digest from a
    // superseded decision, never its instructions. For automatic follows use
    // the immediately preceding output, not an arbitrary earlier revision.
    let old: Option<String> = c
        .query_row(
            "SELECT json_extract(body,'$.data.digest') FROM mission_log
         WHERE mission=? AND json_extract(body,'$.event') IN ('answer','rework_decision')
         AND json_extract(body,'$.data.rev')=? AND length(json_extract(body,'$.data.digest'))>0
         ORDER BY seq DESC LIMIT 1",
            params![m.id, w.rev],
            |row| row.get(0),
        )
        .optional()?;
    if old.is_some() {
        return Ok(old);
    }
    Ok(c.query_row(
        "SELECT json_extract(body,'$.digest') FROM events WHERE work=? AND rev=?
         AND kind IN ('files.measured','files.checked','release.requested')
         AND length(json_extract(body,'$.digest'))>0 ORDER BY seq DESC LIMIT 1",
        params![w.id, w.rev - 1],
        |row| row.get(0),
    )
    .optional()?)
}

pub(crate) fn start_digest(w: &Work) -> Result<Option<String>> {
    if w.duty != "lead" || w.rev < 2 || w.mission.is_empty() {
        return Ok(None);
    }
    let c = store::db()?;
    let m = load(&c, &w.mission)?;
    let data = &m.controller_answer;
    if data["rev"] == w.rev && !data["submissionVersion"].is_null() {
        ensure!(
            data["submissionVersion"] == m.submission["version"]
                && data["submissionSha256"] == m.submission["sha256"],
            "主控决定与当前附件不符"
        );
        peer::read_text(&m)?;
    }
    input_digest(&c, &m, w)
}

// Criterion positions are contract-bound by validate_checks. Wording, line
// numbers and candidate IDs can all change while the same tests stay red.
pub(super) fn assess(c: &Connection, m: &Mission, w: &Work) -> Result<Value> {
    agent::validate_checks(w, &m.verdict)?;
    let reports = decisions(c, m)?;
    let prior = reports
        .last()
        .filter(|p| p["submission"] == m.submission["version"]);
    let checks = m.verdict.as_array().context("缺少复核意见")?;
    let states: Vec<_> = checks.iter().map(|r| text(r, "status")).collect();
    let mut gained = vec![];
    let mut lost = vec![];
    let mut unresolved = vec![];
    let mut repeated = vec![];
    let mut newly_tested = vec![];
    let mut lost_proof = vec![];
    let mut still_untested = false;
    for (i, &status) in states.iter().enumerate() {
        if status != "pass" {
            unresolved.push(i + 1);
        }
        if let Some(prev) = prior {
            let old = prev["states"][i].as_str().context("缺少上轮逐项结论")?;
            match (old, status) {
                ("pass", "pass") => {}
                ("pass", _) => lost.push(i + 1),
                (_, "pass") => gained.push(i + 1),
                _ => {
                    repeated.push(i + 1);
                    if matches!(old, "untested" | "blocked") && status == "fail" {
                        newly_tested.push(i + 1);
                    }
                    if old == "fail" && status == "untested" {
                        lost_proof.push(i + 1);
                    }
                    still_untested |= old == "untested" && status == "untested";
                }
            }
        }
    }
    let unchanged = prior.is_some_and(|p| p["digest"] == w.digest);
    let progress =
        gained.len() > lost.len() || (newly_tested.len() > lost_proof.len() && lost.is_empty());
    let mut flat = 0;
    let mut directed = false;
    if let Some(prev) = prior
        && !progress
    {
        // A deliberate extension or answer has already brought this issue
        // to the controller. Allow one extra distinct experiment for it.
        directed = prev["states"] == json!(states)
            && (prev["directed"] == true || matches!(text(prev, "action"), "ask" | "exhausted"));
        if prev["action"] == "repair" {
            flat = prev["flat"]
                .as_u64()
                .filter(|n| *n <= MAX_FIXES)
                .context("上次返工记录不完整")?
                + 1;
        }
    }
    // With just one remaining repair, reserve it for a different approach if
    // the only outstanding defect has been reproduced with identical evidence.
    let single_failure = match unresolved.as_slice() {
        [n] if states[n - 1] == "fail" => Some(hash(checks[n - 1].to_string())),
        _ => None,
    };
    let reproduced = single_failure.is_some()
        && prior.is_some_and(|p| p["singleFailure"] == json!(single_failure));
    let remaining = m.limit.saturating_sub(m.fixes);
    let (ask, signal) = if states.contains(&"blocked") {
        (
            true,
            "独立复核标出必须裁决的阻塞项。请明确原范围内可采用的方案或可用依据。",
        )
    } else if prior.is_none() {
        (
            false,
            "本版材料首次发现可返修项，按逐项意见自主修复并验证。",
        )
    } else if progress {
        (
            false,
            "通过项净增加或原来未能验证的项已有实测失败，继续修复剩余问题。",
        )
    } else if unchanged {
        (
            true,
            "候选内容未变，复核未改善。请指出遗漏的输入、复现方法或不同修复方向。",
        )
    } else if lost.len() > gained.len() {
        (
            true,
            "已通过项出现净回退。请协助定位冲突，给出同时满足原条件的方向。",
        )
    } else if still_untested {
        (
            true,
            "同一项仍无法验证。请指出原授权内可用的验证办法或证据位置。",
        )
    } else if remaining == 1 && reproduced && !directed {
        (
            true,
            "唯一的失败项及证据原样复现。请为最后一次返工指出不同的修复方向。",
        )
    } else if flat >= if directed { 3 } else { 2 } {
        (
            true,
            "多次自主返工后通过项没有净增加。请核对历次尝试，给出不同的诊断路径或修复方向。",
        )
    } else {
        (false, "候选内容有变化但复核尚未改善，继续自主排查。")
    };
    let (action, reason) = if remaining == 0 {
        ("exhausted", extension::EXHAUSTED.to_string())
    } else if !ask {
        ("repair", signal.to_string())
    } else if m.questions < MAX_QUESTIONS {
        ("ask", format!("未通过项 {unresolved:?}。{signal}"))
    } else {
        (
            "stop",
            format!("{signal} 已达三次提问上限，停止自动推进。请主控核查后决定是否退修。"),
        )
    };
    let summary: Vec<_> = unresolved
        .iter()
        .map(|&n| {
            let row = &checks[n - 1];
            json!({"index":n,"actual":clip(text(row,"actual"),256),
            "evidence":clip(text(row,"evidence"),256)})
        })
        .collect();
    let decision = json!({
        "seq":w.candidate_seq,"rev":w.rev,"reviewer":m.reviewer,"digest":w.digest,
        "submission":m.submission["version"],"states":states,"unresolved":unresolved,
        "gained":gained,"lost":lost,"repeated":repeated,"unchanged":unchanged,
        "flat":flat,"directed":directed,"action":action,"reason":reason,
        "newlyTested":newly_tested,"lostProof":lost_proof,
        "singleFailure":single_failure,"reproduced":reproduced,
        "remaining":remaining,"issues":summary,
        "attempt":clip(if w.reply.is_empty() {&w.plan} else {&w.reply},1024)
    });
    log(c, m, "review_decision", decision.clone())?;
    Ok(decision)
}
