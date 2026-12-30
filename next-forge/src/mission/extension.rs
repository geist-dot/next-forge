//! A single decision about a completed, unsuccessful review. There is no
//! independent operation to edit a limit or replace the reviewer's input.
use super::*;

pub(super) const EXHAUSTED: &str = "返工预算已用完，请核查现有成果";

// Older hosts rolled back the failed retry and wrote a generic blocked event
// with null detail. Require the same review and report in both formats. Do not
// rely on the localized reason alone or on the public history's last 100 rows.
fn eligible(c: &Connection, m: &Mission, w: &Work) -> Result<u64> {
    ensure!(
        m.phase == "blocked"
            && m.reason == EXHAUSTED
            && !m.needs_answer
            && m.review
            && m.fixes == m.limit
            && m.limit <= MAX_FIXES
            && !m.reviewer.is_empty()
            && !m.basis.is_empty()
            && !flow::passes(&m.verdict),
        "仅独立复核未通过且返工次数耗尽的阻塞委托可追加"
    );
    validate_stop(c, m, w, Stop::Exhausted)?;
    Ok(MAX_FIXES - m.limit)
}

enum Stop {
    Exhausted,
    Advice,
    QuestionLimit,
}

pub(super) fn verify_limit(c: &Connection, m: &Mission, w: &Work) -> Result<()> {
    ensure!(
        m.review
            && m.phase == "blocked"
            && m.questions == assistance::MAX_QUESTIONS
            && m.question_stop["work"] == m.reviewer
            && m.question_stop["seq"] == w.candidate_seq
            && m.question_stop["text"] == m.reason
            && !flow::passes(&m.verdict),
        "提问超限记录与独立复核不符"
    );
    validate_stop(c, m, w, Stop::QuestionLimit)
}

// All late decisions must refer to the actual completed review,
// even after ordinary messages have displaced it from the public history.
fn validate_stop(c: &Connection, m: &Mission, w: &Work, kind: Stop) -> Result<()> {
    ensure!(
        w.id == m.lead
            && w.mission == m.id
            && w.duty == "lead"
            && w.status == "review"
            && w.approval_seq == 0
            && w.candidate_seq > 0
            && !w.thread.is_empty()
            && !w.turn.is_empty()
            && w.release_rules.as_ref().is_some_and(|r| r.structured)
            && (!m.peer || (m.submission.is_object() && m.submission["sha256"] == m.incorporated)),
        "原工作、对话、候选或外部材料不匹配"
    );
    let reviewer = store::load(c, &m.reviewer)?;
    ensure!(
        reviewer.id == m.reviewer
            && reviewer.mission == m.id
            && reviewer.parent == w.id
            && reviewer.duty == "review"
            && reviewer.status == "done",
        "原独立复核工作未正常结束或归属不符"
    );
    agent::validate_checks(w, &m.verdict)?;
    let mut stmt = c.prepare(
        "SELECT body FROM mission_log WHERE mission=?
         AND json_extract(body,'$.event') IN ('reviewing','review_report','blocked','working')
         ORDER BY seq DESC LIMIT 3",
    )?;
    let mut rows = stmt.query([&m.id])?;
    let mut next = || -> Result<Value> {
        let row = rows.next()?.context("缺少原复核记录")?;
        Ok(serde_json::from_str(&row.get::<_, String>(0)?)?)
    };
    let stop = next()?;
    let report = next()?;
    let start = next()?;
    let detail = &stop["data"]["detail"];
    ensure!(
        stop["event"] == "blocked"
            && stop["phase"] == "blocked"
            && stop["data"]["reason"] == m.reason
            && (match kind {
                Stop::Advice =>
                    detail["event"] == "review_help"
                        && detail["request"] == m.questions
                        && detail["work"] == m.reviewer
                        && detail["seq"] == w.candidate_seq
                        && detail["rev"] == w.rev
                        && detail["basis"] == m.basis
                        && detail["submission"] == m.submission
                        && detail["fixes"] == m.fixes
                        && detail["limit"] == m.limit,
                Stop::QuestionLimit =>
                    detail["event"] == "question_limit" && detail["seq"] == w.candidate_seq,
                Stop::Exhausted =>
                    detail.is_null()
                        || (detail["event"] == "review_exhausted"
                            && detail["work"] == m.reviewer
                            && detail["seq"] == w.candidate_seq),
            })
            && report["event"] == "review_report"
            && report["phase"] == "reviewing"
            && report["data"]["work"] == m.reviewer
            && report["data"]["seq"] == w.candidate_seq
            && report["data"]["checks"] == m.verdict
            && start["event"] == "reviewing"
            && start["phase"] == "reviewing"
            && start["data"]["detail"]["work"] == m.reviewer
            && start["data"]["detail"]["seq"] == w.candidate_seq,
        "复核记录与本次阻塞或当前候选不符"
    );
    Ok(())
}

pub(super) fn offer(c: &Connection, m: &Mission, w: &Work) -> Value {
    match eligible(c, m, w) {
        Ok(mut n) => {
            let mut offer = json!({"seq":w.candidate_seq,"reviewer":m.reviewer});
            if let Some(t) = &m.team {
                while n > 0 {
                    let Err(reason) = t.ensure_extension(m, n) else {
                        break;
                    };
                    offer["reason"] = json!(format!("追加 {n} 次时，{reason}"));
                    n -= 1;
                }
            }
            offer["maxAdd"] = json!(n);
            offer
        }
        Err(_) => Value::Null,
    }
}

enum Decision {
    Advise,
    Extend(u64),
}

fn validate(c: &Connection, m: &Mission, w: &Work, q: &Value) -> Result<Decision> {
    ensure!(
        q["id"] == m.id && q["epoch"] == m.epoch && q["seq"] == w.candidate_seq,
        "委托或候选已变化，请重新读取"
    );
    if q["action"] == "advise" {
        ensure!(
            q.as_object().is_some_and(|o| o.keys().all(|k| matches!(
                k.as_str(),
                "cmd" | "action" | "id" | "op" | "token" | "epoch" | "seq" | "text"
            ))) && m.phase == "blocked"
                && m.needs_answer
                && m.review
                && !flow::passes(&m.verdict)
                && (1..=assistance::MAX_QUESTIONS).contains(&m.questions)
                && m.fixes < m.limit
                && m.limit <= MAX_FIXES
                && !m.basis.is_empty(),
            "仅可明确答复当前未解决的复核求助，不可附带其他操作"
        );
        required(q, "text", 8192)?;
        validate_stop(c, m, w, Stop::Advice)?;
        return Ok(Decision::Advise);
    }
    ensure!(
        q.as_object().is_some_and(|o| o.keys().all(|k| matches!(
            k.as_str(),
            "cmd" | "action" | "id" | "op" | "token" | "epoch" | "seq" | "add" | "confirm"
        ))),
        "追加返工不接受其他参数或替代意见"
    );
    ensure!(q["confirm"] == true, "请明确确认追加并立即返工一次");
    let max = eligible(c, m, w)?;
    ensure!(max > 0, "已达返工总上限 {MAX_FIXES} 次");
    let add = q["add"]
        .as_u64()
        .filter(|n| (1..=max).contains(n))
        .with_context(|| format!("追加次数必须是 1 至 {max} 的整数"))?;
    if let Some(t) = &m.team {
        t.ensure_extension(m, add)?;
    }
    Ok(Decision::Extend(add))
}

pub(super) fn prepare(c: &Connection, m: &Mission, q: &Value) -> Result<Value> {
    let w = store::load(c, &m.lead)?;
    validate(c, m, &w, q)?;
    let mut proof = flow::packet(c, m, &w)?;
    ensure!(proof["ready"] == true, "原候选已失效");
    ensure!(!w.digest.is_empty(), "缺少封存摘要");
    proof["copy"] = workspace::resume_proof(c, &w)?;
    proof["serial"] = json!(m.serial);
    proof["thread"] = json!(w.thread);
    Ok(proof)
}

pub(super) fn apply(
    c: &Connection,
    m: &mut Mission,
    w: &Work,
    q: &Value,
    proof: &Value,
    origin: &str,
) -> Result<()> {
    let decision = validate(c, m, w, q)?;
    verification::consume(c, m, w, proof)?;
    ensure!(
        proof["serial"] == m.serial
            && proof["id"] == w.id
            && proof["rev"] == w.rev
            && proof["seq"] == w.candidate_seq
            && proof["thread"] == w.thread
            && proof["ready"] == true
            && proof["reviewBasis"] == m.basis,
        "核验期间委托已变化，请重新读取"
    );
    clearance::recheck_basis(c, w, &m.basis)?;
    // The two large directory scans ran outside this transaction. As with
    // release, verify the small immutable attachment again at the decision.
    peer::verify_attached(m, w)?;
    workspace::pin_resume_base(c, w, &proof["copy"])?;
    let Decision::Extend(add) = decision else {
        let answer = assistance::decision(c, m, w, q, origin, &w.digest)?;
        flow::repair_review(c, m, w, Some(&answer))?;
        m.controller_answer = answer;
        return Ok(());
    };
    let old = m.limit;
    m.limit += add;
    log(
        c,
        m,
        "fixes_extended",
        json!({
            "by":origin,"op":q["op"],"seq":w.candidate_seq,"reviewer":m.reviewer,
            "fixes":m.fixes,"previousMax":old,"add":add,"maxFixes":m.limit
        }),
    )?;
    flow::repair_review(c, m, w, None)
}
