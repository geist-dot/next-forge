//! A single authenticated review, independent from the release decision.
//! Receipt interruption and recovery are neither a new review nor a new
//! controller decision and must not displace advice or extension history.
use super::*;

#[derive(Debug)]
pub(super) struct ReceiptCheck;
impl std::fmt::Display for ReceiptCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("复验凭据复核未通过")
    }
}

pub(in crate::mission) fn review_identity(w: &Work) -> Value {
    json!({"instance":w.instance,"rev":w.rev,"session":hash(json!([w.thread,w.turn]).to_string())})
}

// Compute the same immutable key at submission and each subsequent use.
// No current owner, counters or mutable explanation participates in this key.
fn original(
    c: &Connection,
    m: &Mission,
    w: &Work,
    proof: &Value,
    submitting: bool,
) -> Result<Value> {
    let reviewer = store::load(c, &m.reviewer)?;
    let released = m.phase == "delivered";
    ensure!(
        (if released {
            w.status == "released" && w.approval_seq > w.candidate_seq
        } else {
            w.status == "review" && w.approval_seq == 0
        }) && (if submitting {
            m.phase == "reviewing" && reviewer.status == "running"
        } else {
            reviewer.status == "done"
        }) && reviewer.id == m.reviewer
            && reviewer.mission == m.id
            && reviewer.parent == w.id
            && reviewer.duty == "review"
            && reviewer.rev == 1
            && !reviewer.instance.is_empty()
            && !reviewer.thread.is_empty()
            && !reviewer.turn.is_empty(),
        "原审查实例未正常结束或已失效"
    );
    agent::validate_checks(w, &m.verdict)?;
    let mut stmt = c.prepare(
        "SELECT seq,body FROM mission_log WHERE mission=? AND
        json_extract(body,'$.event') IN ('reviewing','review_report','working','verifying')
        ORDER BY seq DESC LIMIT 2",
    )?;
    let mut rows = stmt.query([&m.id])?;
    let mut next = || -> Result<(i64, Value)> {
        let row = rows.next()?.context("缺少独立审查原始事件")?;
        Ok((
            row.get(0)?,
            serde_json::from_str(&row.get::<_, String>(1)?)?,
        ))
    };
    let (report_seq, report) = next()?;
    let (start_seq, start) = next()?;
    let data = &report["data"];
    let begin = &start["data"]["detail"];
    ensure!(
        start["event"] == "reviewing"
            && start["phase"] == "reviewing"
            && begin["attempt"] == m.attempt
            && begin["work"] == m.reviewer
            && begin["seq"] == w.candidate_seq
            && report["event"] == "review_report"
            && report["phase"] == "reviewing"
            && data["attempt"] == m.attempt
            && data["work"] == m.reviewer
            && data["seq"] == w.candidate_seq
            && data["identity"] == review_identity(&reviewer)
            && data["checks"] == m.verdict,
        "原始审查报告与本次实例、复验或候选不符"
    );
    let (read_seq, read): (i64, String) = c
        .query_row(
            "SELECT seq,body FROM mission_log WHERE mission=?
        AND seq>? AND seq<? AND json_extract(body,'$.event')='verification.read'
        AND json_extract(body,'$.phase')='reviewing' AND json_extract(body,'$.data')=?
        ORDER BY seq DESC LIMIT 1",
            params![
                m.id,
                start_seq,
                report_seq,
                read_stamp(&reviewer, proof).to_string()
            ],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .context("缺少本次独立审查取证记录")?;
    Ok(
        json!({"attempt":m.attempt,"seq":w.candidate_seq,"work":m.reviewer,
        "op":data["op"],"report":report_seq,"sha256":hash(json!([proof,start_seq,start,
            read_seq,read,report_seq,report,w.instance,w.thread,w.turn]).to_string())}),
    )
}

fn receipt(w: &Work, key: &Value) -> Value {
    json!({"recorded":true,"candidate":w.candidate_seq,"review":key})
}

pub(in crate::mission) fn submission(c: &Connection, m: &Mission, w: &Work) -> Result<Value> {
    let key = original(c, m, w, &committed(c, m, w, "passed")?, true)?;
    Ok(receipt(w, &key))
}

pub(super) fn verified(c: &Connection, m: &Mission, w: &Work, proof: &Value) -> Result<Value> {
    // A tool replay may occur between verdict submission and turn end.
    // All consumers require a completed turn, not just the submission.
    let running = m.phase == "reviewing" && store::load(c, &m.reviewer)?.status == "running";
    let key = original(c, m, w, proof, running)?;
    let signature = hash(json!(["forge_verdict",{"checks":m.verdict}]).to_string());
    ensure!(
        prior(c, text(&key, "op"), &signature)? == Some(receipt(w, &key)),
        "审查提交操作已失效"
    );
    if matches!(m.phase.as_str(), "ready" | "delivered") {
        ensure!(flow::passes(&m.verdict), "独立审查未通过");
        if m.phase == "ready" {
            ready(c, m, &key)?;
        } else {
            delivery(c, m, w, &key)?;
        }
    }
    Ok(key)
}

fn binding(c: &Connection, m: &Mission, w: &Work, resuming: bool) -> Result<Value> {
    ensure!(
        !m.needs_answer
            && m.question_stop.is_null()
            && store::load(c, &m.reviewer)?.status == "done",
        "审查已在等待主控"
    );
    let review = verified(c, m, w, &committed(c, m, w, "passed")?)?;
    let key = json!({"review":review,"fixes":m.fixes,"limit":m.limit,"questions":m.questions});
    let (_, stop) = last(
        c,
        m,
        &[
            "reviewing",
            "review_report",
            "working",
            "blocked",
            "ready",
            "delivered",
            "verifying",
            "verification.interrupted",
            "verification.recovered",
        ],
    )?;
    if resuming {
        ensure!(
            stop["event"] == "verification.interrupted"
                && stop["phase"] == "blocked"
                && stop["data"]["binding"] == key
                && stop["data"]["reason"] == m.reason,
            "不是此审查的复验凭据中断"
        );
    } else {
        ensure!(stop["event"] == "review_report", "审查之后已有其他决定");
    }
    Ok(key)
}

fn last(c: &Connection, m: &Mission, events: &[&str]) -> Result<(i64, Value)> {
    let (n, raw): (i64, String) = c.query_row(
        "SELECT seq,body FROM mission_log WHERE mission=? AND json_extract(body,'$.event')
         IN (SELECT value FROM json_each(?)) ORDER BY seq DESC LIMIT 1",
        params![m.id, json!(events).to_string()],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok((n, serde_json::from_str(&raw)?))
}

fn ready(c: &Connection, m: &Mission, key: &Value) -> Result<i64> {
    let (n, event) = last(c, m, &["ready"])?;
    let detail = &event["data"]["detail"];
    ensure!(
        n > key["report"].as_i64().context("无报告编号")?
            && event["phase"] == "ready"
            && detail["review"] == *key
            && detail["seq"] == key["seq"]
            && detail["reviewer"] == m.reviewer,
        "待批准记录与独立审查不符"
    );
    Ok(n)
}

// The approval operation's existing signature pins the original authority,
// not the current owner (which may change after revocation).
fn delivery(c: &Connection, m: &Mission, w: &Work, key: &Value) -> Result<()> {
    let (n, event) = last(c, m, &["delivered"])?;
    let d = &event["data"]["detail"];
    let auth = &d["authority"];
    let (_, proof) = clearance::approved(c, w)?;
    ensure!(
        event["phase"] == "delivered"
            && n > key["report"].as_i64().context("无报告编号")?
            && d["seq"] == w.candidate_seq
            && d["digest"] == w.digest
            && d["path"] == w.published
            && d["attempt"] == m.attempt
            && d["submission"] == m.submission
            && d["approval"] == w.approval_seq
            && proof["basis"] == m.basis
            && d["checks"] == m.approval_checks
            && proof["checks"] == m.approval_checks
            && auth["review"] == *key
            && auth["by"] == d["by"]
            && auth["epoch"] == event["epoch"],
        "交付、原审查与批准记录不一致"
    );
    let op = text(&proof, "op");
    let mut request = flow::approval_request(m, w, &m.approval_checks, auth);
    request["cmd"] = json!("approve_release");
    request["id"] = json!(w.id);
    request["rev"] = json!(w.rev);
    request["op"] = json!(op);
    let signature: String =
        c.query_row("SELECT signature FROM ops WHERE id=?", [op], |r| r.get(0))?;
    ensure!(
        signature == hash(request.to_string()),
        "原批准来源或操作已变化"
    );
    let decision = &auth["decision"];
    match text(auth, "by") {
        "independent_review" => ensure!(
            decision.is_null() && m.approval_checks == m.verdict,
            "自动交还与原审查不符"
        ),
        "external" | "operator" => {
            ensure!(ready(c, m, key)? < n, "批准前未进入待验收");
            let op = text(decision, "op");
            let mut expected = json!({"id":m.id,"lead":m.lead,"epoch":event["epoch"],
                "phase":"delivered","op":op,"verification":m.verification,"attempt":m.attempt});
            if let Some(s) = &m.supervision {
                expected["structure"] = json!(s.structure);
                if let Some(summary) = s.adaptive_summary() {
                    expected["adaptive"] = summary;
                }
            }
            ensure!(
                prior(c, op, text(decision, "signature"))? == Some(expected),
                "明确批准操作收据失效"
            );
        }
        _ => bail!("批准来源不明"),
    }
    Ok(())
}

pub(in crate::mission) fn interrupt(
    c: &Connection,
    m: &mut Mission,
    error: &anyhow::Error,
    why: &str,
) -> Result<bool> {
    // Receipt availability at tick is not evidence of what happened in
    // prepare: the file may already have been restored.
    if m.phase == "reviewing" && m.verdict.is_null() && !m.verification.is_null() {
        return preparation::interrupt(c, m, error);
    }
    if m.phase != "reviewing" || !error.is::<ReceiptCheck>() {
        return Ok(false);
    }
    let lead = store::load(c, &m.lead)?;
    let Ok(key) = binding(c, m, &lead, false) else {
        return Ok(false);
    };
    m.phase = "blocked".into();
    m.epoch += 1;
    m.reason = format!("审查收工后复验凭据中断，请恢复本次原件：{why}");
    log(
        c,
        m,
        "verification.interrupted",
        json!({"reason":m.reason,"binding":key}),
    )?;
    Ok(true)
}

pub(super) fn held(c: &Connection, m: &Mission, w: &Work) -> Result<Value> {
    ensure!(
        m.phase == "blocked" && !store::paused(c)?,
        "没有可接续的审查或调度已暂停"
    );
    binding(c, m, w, true)
}

pub(super) fn resume(
    c: &Connection,
    m: &mut Mission,
    w: &Work,
    q: &Value,
    checked: &Value,
) -> Result<()> {
    let key = held(c, m, w)?;
    let packet = &checked["packet"];
    ensure!(
        key == checked["resumeReview"]
            && packet["reviewBasis"] == m.basis
            && packet["ready"] == true
            && q["seq"] == w.candidate_seq,
        "审查恢复期间候选已更换"
    );
    clearance::recheck_basis(c, w, &m.basis)?;
    peer::verify_attached(m, w)?;
    check_record(c, m, w, "passed")?;
    m.phase = "reviewing".into();
    m.reason.clear();
    log(
        c,
        m,
        "verification.recovered",
        json!({"binding":key,"op":q["op"]}),
    )?;
    // One transaction, including the ordinary decision and operation receipt.
    flow::advance(c, m, w, packet)
}
