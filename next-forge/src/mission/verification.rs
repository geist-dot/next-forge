//! A mission points to one attempt, never to "the last successful test".
use super::*;
mod desk;
mod entry;
pub(super) use entry::entry_record;
pub(crate) use entry::prepare_entry;
mod evidence;
mod host;
mod preparation;
pub(super) use preparation::resume_deferred;
pub(crate) use preparation::{gate, pre_dispatch};
mod review;
pub(super) use review::{interrupt, review_identity, submission};
#[cfg(test)]
pub(in crate::mission) use {evidence::audit, host::inputs};
mod worker;
#[cfg(test)]
pub(in crate::mission) use worker::record;
mod view;
pub(super) use view::present;
pub(crate) use worker::{drive, waiting};

// The package, not the copy being tested, defines the required checks.
const REQUIRED: &str = include_str!("verification/required.txt");

fn valid_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn folder(id: &str) -> Result<PathBuf> {
    ensure!(valid_id(id), "复验尝试号无效");
    // Keep the same extended spelling for Python, Cargo, the transient
    // registry, both Run ownership receipts and our subsequent rechecks.
    host::plain(&root(), true)?;
    Ok(root().canonicalize()?.join("v").join(id))
}

pub(super) fn select(q: &Value) -> Result<Value> {
    ensure!(
        q.get("verify").is_none()
            && q.get("verifier").is_none()
            && q["releaseRules"].get("verification").is_none(),
        "只可用 verification 指定受信方案"
    );
    let Some(plan) = q.get("verification") else {
        ensure!(q.get("labSeed").is_none(), "只有隔离复验演练可导入种子");
        return Ok(Value::Null);
    };
    if *plan == desk::PLAN {
        return desk::select(q);
    }
    ensure!(
        *plan == host::PLAN
            && flag(q, "review", true)?
            && q.get("solo").is_none()
            && q["confirm"] == true,
        "受信复验只支持 forge-offline-v1、显式确认及独立审查"
    );
    let project = match text(q, "mode") {
        "copy" if q.get("labSeed").is_none() => text(q, "project"),
        "lab"
            if q.get("project").is_none()
                && env::var_os("NEXT_FORGE_HOME").is_some()
                && env::var_os("NEXT_FORGE_LAB_SEED").as_deref()
                    == Some(std::path::Path::new(text(q, "labSeed")).as_os_str()) =>
        {
            text(q, "labSeed")
        }
        _ => bail!("复验要求真实副本，演练仅限已配置的一次性种子"),
    };
    let project = workspace::source(project)?;
    #[cfg(not(test))]
    host::local(&host::installed()?, std::path::Path::new(&project))?;
    let _ = project;
    Ok(host::installation()?.0)
}

pub(super) fn selected(c: &Connection, m: &Mission) -> Result<bool> {
    let created:Option<String>=c.query_row("SELECT body FROM mission_log WHERE mission=? AND
        CASE WHEN json_valid(body) THEN json_extract(body,'$.event')='created' END ORDER BY seq LIMIT 1",
        [&m.id],|r|r.get(0)).optional()?;
    let event: Value = created
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?
        .unwrap_or_default();
    ensure!(
        event["data"]["verification"] == m.verification,
        "复验授权记录不一致"
    );
    if m.verification.is_null() {
        ensure!(m.attempt.is_empty(), "无授权的复验记录");
        return Ok(false);
    }
    ensure!(
        m.review
            && (m.verification["id"] == host::PLAN
                || m.verification["id"] == desk::PLAN && m.team.is_some())
            && event["data"]["lead"] == m.lead,
        "复验授权已失效"
    );
    Ok(true)
}

fn ticket(m: &Mission, w: &Work) -> Result<Value> {
    ensure!(
        w.id == m.lead
            && w.mission == m.id
            && w.duty == "lead"
            && w.candidate_seq > 0
            && !m.basis.is_empty()
            && valid_id(&m.attempt),
        "复验没有匹配候选"
    );
    Ok(
        json!({"attempt":m.attempt,"mission":m.id,"lead":w.id,"rev":w.rev,"seq":w.candidate_seq,
       "digest":w.digest,"reviewBasis":m.basis,"submission":m.submission,"plan":m.verification}),
    )
}
pub(super) fn queue(c: &Connection, m: &mut Mission, w: &Work) -> Result<()> {
    ensure!(
        m.attempt.is_empty() && w.status == "review" && selected(c, m)?,
        "候选已有复验或已失效"
    );
    clearance::recheck_basis(c, w, &m.basis)?;
    peer::verify_attached(m, w)?;
    m.attempt = id();
    let t = ticket(m, w)?;
    c.execute(
        "INSERT INTO verification_runs VALUES(?,?,?,'pending','null')",
        params![m.attempt, m.id, t.to_string()],
    )?;
    flow::shift(c, m, "verifying", "等待受管复验", t)
}
fn current(c: &Connection, m: &Mission, w: &Work) -> Result<(String, Value, Value)> {
    let (raw, state, record): (String, String, String) = c
        .query_row(
            "SELECT ticket,state,result FROM verification_runs WHERE id=? AND mission=?",
            params![m.attempt, m.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .context("复验记录缺失")?;
    let t = ticket(m, w)?;
    ensure!(raw == t.to_string() && selected(c, m)?, "复验已过期或换版");
    Ok((state, t, serde_json::from_str(&record)?))
}
// The durable identity can still be checked during a filesystem outage.
// It is not evidence of validity: advancing always requires check_record.
fn committed(c: &Connection, m: &Mission, w: &Work, state: &str) -> Result<Value> {
    let (saved, t, result) = current(c, m, w)?;
    ensure!(
        saved == state && result["state"] == state,
        "没有同版有效的 {state} 收据"
    );
    let fingerprint = hash(json!([t, result]).to_string());
    let recorded:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM mission_log WHERE mission=? AND
        json_extract(body,'$.event')='verification.result' AND json_extract(body,'$.data.sha256')=?)",
        params![m.id,fingerprint],|r|r.get(0))?;
    ensure!(recorded, "复验结果未登记或记录损坏");
    let receipt = &result["receipt"];
    ensure!(
        receipt["exit"] == result["exit"]
            && receipt["state"] == state
            && receipt["reason"] == result["reason"],
        "复验收据或日志已损坏"
    );
    Ok(
        json!({"source":"verification","mission":m.id,"lead":w.id,"rev":w.rev,"seq":w.candidate_seq,
        "attempt":m.attempt,"digest":w.digest,"reviewBasis":m.basis,
        "submissionVersion":m.submission["version"],"submissionSha256":m.submission["sha256"],
        "plan":m.verification["id"],"planSha256":hash(m.verification.to_string()),
        "basis":{"entry":m.verification["entry"],"lifecycle":m.verification["lifecycle"],
                 "runner":m.verification["runner"],"installation":m.verification["configuration"],
                 "requiredChecks":m.verification["requiredChecks"]},
        "suite":m.verification["suite"],"sha256":fingerprint,"receipt":receipt}),
    )
}
fn check_record(c: &Connection, m: &Mission, w: &Work, state: &str) -> Result<Value> {
    ensure!(
        host::for_work(m, w)?.0 == m.verification,
        "复验方案已更换或过期"
    );
    let proof = committed(c, m, w, state)?;
    let exit = proof["receipt"]["exit"]
        .as_i64()
        .and_then(|x| i32::try_from(x).ok())
        .context("无退出结果")?;
    ensure!(
        evidence::audit(&ticket(m, w)?, exit, &PathBuf::from(&w.published))? == proof["receipt"],
        "复验收据或日志已损坏"
    );
    Ok(proof)
}
// Before submission there is only a machine receipt. Afterwards no path
// (including the negative branch) may consume the cached verdict alone.
pub(super) fn passed(c: &Connection, m: &Mission, w: &Work) -> Result<Value> {
    if !selected(c, m)? {
        return Ok(Value::Null);
    }
    let proof = check_record(c, m, w, "passed").context(review::ReceiptCheck)?;
    clearance::recheck_basis(c, w, &m.basis)?;
    peer::verify_attached(m, w)?;
    if m.verdict.is_null() && !matches!(m.phase.as_str(), "ready" | "delivered") {
        let submitted:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM mission_log WHERE mission=? AND
            json_extract(body,'$.event')='review_report' AND json_extract(body,'$.data.attempt')=?)",
            params![m.id,m.attempt],|r|r.get(0))?;
        ensure!(!submitted, "已提交的独立审查结论丢失");
        return Ok(Value::Null);
    }
    review::verified(c, m, w, &proof)
}

// Rebind the preflight to the exact completed review under the decision writer.
pub(super) fn consume(c: &Connection, m: &Mission, w: &Work, packet: &Value) -> Result<Value> {
    let key = passed(c, m, w)?;
    if !m.verification.is_null() {
        ensure!(
            key.is_object()
                && packet["reviewKey"] == key
                && packet["reviewBasis"] == m.basis
                && packet["ready"] == true
                && store::load(c, &m.reviewer)?.status == "done",
            "待消费的原审查、候选或复验凭据已失效"
        );
    }
    Ok(key)
}

pub(crate) fn prepare_review(reviewer: &Work, w: &Work) -> Result<()> {
    let checked = pre_dispatch(reviewer, Some(w));
    if !matches!(&checked, Ok(Value::Null)) {
        let refusal = store::tx(|c| gate(c, reviewer, &store::load(c, &reviewer.id)?, checked))?;
        if let Some(why) = refusal {
            bail!("{why}")
        }
    }
    Ok(())
}
pub(crate) fn before_review(reviewer: &Work, w: &Work) -> Result<()> {
    let c = store::db()?;
    let m = load(&c, &reviewer.mission)?;
    if selected(&c, &m)? {
        ensure!(
            m.phase == "reviewing"
                && m.reviewer == reviewer.id
                && flow::packet(&c, &m, w)?["ready"] == true,
            "复核依据或复验结果失效"
        );
    }
    Ok(())
}
fn read_stamp(w: &Work, data: &Value) -> Value {
    let mut stamp = json!({"work":w.id,"instance":w.instance,"rev":w.rev,"attempt":data["attempt"],
        "sha256":hash(data.to_string())});
    if w.duty == "review" {
        stamp["identity"] = review_identity(w);
    }
    stamp
}
pub(super) fn review_context(
    c: &Connection,
    m: &Mission,
    lead: &Work,
    w: &Work,
    v: &mut Value,
) -> Result<()> {
    if selected(c, m)? {
        let receipt = check_record(c, m, lead, "passed")?;
        log(c, m, "verification.read", read_stamp(w, &receipt))?;
        v["verification"] = receipt;
    }
    Ok(())
}
pub(super) fn feedback(c: &Connection, m: &Mission, w: &Work, v: &mut Value) -> Result<()> {
    if v["reviewFeedback"]["source"] == "verification" {
        let feedback = &m.repair_feedback;
        ensure!(v["reviewFeedback"] == *feedback, "反馈不符");
        let (raw,result):(String,String)=c.query_row(
            "SELECT ticket,result FROM verification_runs WHERE id=? AND mission=? AND state='failed'",
            params![text(feedback,"attempt"),m.id],|r|Ok((r.get(0)?,r.get(1)?)))?;
        let ticket: Value = serde_json::from_str(&raw)?;
        let result: Value = serde_json::from_str(&result)?;
        ensure!(
            ticket["lead"] == m.lead
                && ticket["plan"] == m.verification
                && ticket["submission"] == m.submission
                && ticket["seq"] == feedback["seq"]
                && ticket["digest"] == feedback["digest"]
                && ticket["reviewBasis"] == feedback["reviewBasis"]
                && feedback["sha256"] == hash(json!([ticket, result]).to_string())
                && result["receipt"]["reason"] == feedback["facts"]
                && result["receipt"]["run"] == feedback["run"]
                && result["receipt"]["logSha256"] == feedback["logSha256"],
            "原复验与退修事实不一致"
        );
        log(c, m, "verification.read", read_stamp(w, feedback))?;
        v["verificationFeedback"] = feedback.clone();
        v.as_object_mut().unwrap().remove("reviewFeedback");
    }
    Ok(())
}
fn received(c: &Connection, m: &Mission, w: &Work, data: &Value) -> Result<()> {
    let stamp = read_stamp(w, data);
    let ok: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM mission_log WHERE mission=? AND
        json_extract(body,'$.event')='verification.read' AND json_extract(body,'$.data')=?)",
        params![m.id, stamp.to_string()],
        |r| r.get(0),
    )?;
    ensure!(ok, "请先用 forge_mission_context 取回本次复验凭据");
    Ok(())
}
pub(super) fn check_tool(
    c: &Connection,
    m: &Mission,
    lead: &Work,
    w: &Work,
    name: &str,
) -> Result<()> {
    if name == "forge_verdict" && selected(c, m)? {
        clearance::recheck_basis(c, lead, &m.basis)?;
        peer::verify_attached(m, lead)?;
        received(c, m, w, &check_record(c, m, lead, "passed")?)?;
    }
    if m.repair_feedback["source"] == "verification"
        && m.repair_feedback["rev"] == lead.rev
        && (name == "forge_response"
            || (matches!(
                name,
                "forge_inspection" | "forge_direction" | "forge_contribution" | "forge_route_audit"
            ) && m.supervision.as_ref().is_some_and(|s| s.machine_pending())))
    {
        received(c, m, w, &m.repair_feedback)?;
    }
    Ok(())
}
pub(super) fn check_follow(c: &Connection, m: &Mission, w: &Work) -> Result<()> {
    if m.repair_feedback["source"] == "verification" && m.repair_feedback["rev"] == w.rev {
        received(c, m, w, &m.repair_feedback)?;
    }
    Ok(())
}

fn preflight(c: &Connection, m: &Mission, w: &Work) -> Result<()> {
    ensure!(
        w.status == "review" && flow::proof(c, w)?["ready"] == true,
        "复验候选已失效"
    );
    clearance::recheck_basis(c, w, &m.basis)?;
    peer::verify_attached(m, w)
}
pub(super) fn prepare_retry(c: &Connection, m: &Mission, q: &Value) -> Result<Value> {
    let w = store::load(c, &m.lead)?;
    ensure!(
        selected(c, m)?
            && q["confirm"] == true
            && q["attempt"] == m.attempt
            && q["seq"] == w.candidate_seq
            && q["epoch"] == m.epoch
            && !m.attempt.is_empty()
            && matches!(m.phase.as_str(), "blocked" | "ready" | "reviewing")
            && !m.needs_answer
            && m.question_stop.is_null(),
        "请核对当前停止的复验、候选号与决定版"
    );
    let state = current(c, m, &w)?.0;
    if m.phase == "ready" {
        review::verified(c, m, &w, &committed(c, m, &w, "passed")?)?;
    }
    if !m.reviewer.is_empty() && m.phase != "ready" && m.verdict.is_null() {
        let binding = preparation::held(c, m, &w)?;
        ensure!(flow::packet(c, m, &w)?["ready"] == true, "原候选已失效");
        return Ok(json!({"serial":m.serial,"attempt":m.attempt,"prepareReview":binding}));
    }
    if !m.reviewer.is_empty() && m.phase != "ready" && !m.verdict.is_null() {
        // A submitted review must not be discarded or inherited by a new attempt.
        let binding = review::held(c, m, &w)?;
        let packet = flow::packet(c, m, &w)?;
        ensure!(packet["ready"] == true, "原候选已失效");
        return Ok(json!({"serial":m.serial,"attempt":m.attempt,
            "resumeReview":binding,"packet":packet}));
    }
    let recover = m.phase == "blocked"
        && m.reviewer.is_empty()
        && m.reason.starts_with("复验不可验证：")
        && matches!(state.as_str(), "passed" | "failed")
        && check_record(c, m, &w, &state).is_ok();
    ensure!(
        recover
            || matches!(&*state, "unavailable" | "unknown")
            || (state == "passed"
                && check_record(c, m, &w, "passed").is_err()
                && (m.verdict.is_null() || flow::passes(&m.verdict))),
        "未停止或不允许重验"
    );
    ensure!(
        m.reviewer.is_empty()
            || (flow::terminal(&store::load(c, &m.reviewer)?)
                && store::load(c, &m.reviewer)?.status != "unknown"),
        "先核清原审查是否结束"
    );
    preflight(c, m, &w)?;
    Ok(json!({"serial":m.serial,"attempt":m.attempt,"recover":recover}))
}
pub(super) fn retry(
    c: &Connection,
    m: &mut Mission,
    w: &Work,
    q: &Value,
    checked: &Value,
) -> Result<()> {
    ensure!(
        checked["serial"] == m.serial
            && checked["attempt"] == m.attempt
            && q["attempt"] == m.attempt,
        "重验期间已换版"
    );
    if checked["prepareReview"].is_object() {
        return preparation::resume(c, m, w, q, checked);
    }
    if m.phase == "ready" {
        review::verified(c, m, w, &committed(c, m, w, "passed")?)?;
    }
    if checked["resumeReview"].is_object() {
        return review::resume(c, m, w, q, checked);
    }
    if checked["recover"] == true {
        return flow::shift(
            c,
            m,
            "verifying",
            "重新核对原复验凭据",
            json!({"attempt":m.attempt,"op":q["op"]}),
        );
    }
    log(
        c,
        m,
        "verification.retry",
        json!({"attempt":m.attempt,"op":q["op"],"seq":w.candidate_seq}),
    )?;
    m.attempt.clear();
    m.verdict = Value::Null;
    m.reviewer.clear();
    queue(c, m, w)
}
