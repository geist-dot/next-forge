//! Distinguish losing the receipt BEFORE a review turn from an unknown
//! dispatch or a finished review. The diagnostic may be gone by the next tick.
use super::*;

fn identity(c: &Connection, m: &Mission, lead: &Work, r: &Work) -> Result<Value> {
    ensure!(
        lead.status == "review"
            && lead.approval_seq == 0
            && m.verdict.is_null()
            && !m.needs_answer
            && m.question_stop.is_null()
            && r.id == m.reviewer
            && r.duty == "review"
            && r.mission == m.id
            && r.parent == lead.id
            && r.rev == 1
            && valid_id(&r.instance)
            && !r.sent
            && r.thread.is_empty()
            && r.turn.is_empty()
            && r.previous.is_empty(),
        "审查已发出或不属于本版"
    );
    let proof = committed(c, m, lead, "passed")?;
    Ok(
        json!({"attempt":m.attempt,"work":r.id,"instance":r.instance,"seq":lead.candidate_seq,
        "sha256":hash(json!([proof,lead.instance,m.questions,m.fixes,m.limit]).to_string())}),
    )
}

// Run the potentially long candidate scan outside the writer. The result
// is only a preflight; it cannot grant dispatch authority by itself.
pub(crate) fn pre_dispatch(r: &Work, parent: Option<&Work>) -> Result<Value> {
    if r.duty != "review" || r.mission.is_empty() {
        return Ok(Value::Null);
    }
    let c = store::db()?;
    let m = load(&c, &r.mission)?;
    if !selected(&c, &m)? {
        return Ok(Value::Null);
    }
    let lead = store::load(&c, &m.lead)?;
    let key = ticket(&m, &lead)?;
    if let Some(observed) = parent {
        ensure!(ticket(&m, observed)? == key, "审查输入已换版");
    }
    ensure!(
        m.reviewer == r.id
            && lead.status == "review"
            && flow::packet(&c, &m, &lead)?["ready"] == true,
        "审查候选失效"
    );
    Ok(key)
}

// Called under the SAME writer as thread.bound and turn.dispatch. A
// deliberate refusal must commit its event before returning to break_run.
pub(crate) fn gate(
    c: &Connection,
    r: &Work,
    current: &Work,
    checked: Result<Value>,
) -> Result<Option<String>> {
    if r.duty != "review" || r.mission.is_empty() {
        return Ok(None);
    }
    let m = load(c, &r.mission)?;
    if !selected(c, &m)? {
        return Ok(None);
    }
    let lead = store::load(c, &m.lead)?;
    let key = identity(c, &m, &lead, current)?;
    ensure!(
        current.status == "starting"
            && r.instance == current.instance
            && r.rev == current.rev
            && r.id == current.id
            && r.parent == current.parent
            && r.mission == m.id
            && current.path == r.path,
        "原审查领取已失效"
    );
    let clean_claim: bool = c.query_row(
        "SELECT count(*)=1 AND max(kind='instance.claimed'
        AND json_extract(body,'$.instance')=?) FROM events WHERE work=? AND rev=?
        AND kind IN ('instance.claimed','review.receipt_lost','review.deferred','work.error',
        'thread.bound','turn.dispatch','turn.accepted','turn.recovered','work.end','work.checked')",
        params![current.instance, current.id, current.rev],
        |row| row.get(0),
    )?;
    ensure!(clean_claim, "审查已有派发或中断记录");
    let (kind, reason) = if m.phase == "paused" && m.parked == "reviewing" {
        ("review.deferred", "委托暂停，未派发独立审查".to_string())
    } else {
        ensure!(m.phase == "reviewing", "审查不再获授权");
        let confirmed = checked.and_then(|before| {
            ensure!(before == ticket(&m, &lead)?, "审查预检已过期");
            clearance::recheck_basis(c, &lead, &m.basis)?;
            peer::verify_attached(&m, &lead)?;
            ensure!(passed(c, &m, &lead)?.is_null(), "已存在原审查结论");
            Ok(())
        });
        match confirmed {
            Ok(()) => return Ok(None),
            Err(e) if e.is::<review::ReceiptCheck>() => {
                ("review.receipt_lost", clean(&clip(&format!("{e:#}"), 1200)))
            }
            Err(e) => return Err(e),
        }
    };
    store::record(
        c,
        current,
        kind,
        json!({"binding":key,"reason":reason,"epoch":m.epoch}),
    )?;
    Ok(Some(reason))
}

fn failure(c: &Connection, m: &Mission, lead: &Work, blocked: bool) -> Result<Value> {
    let r = store::load(c, &m.reviewer)?;
    ensure!(r.status == "failed", "原审查不是未发送失败");
    let key = identity(c, m, lead, &r)?;
    let mut statement = c.prepare(
        "SELECT seq,kind,body FROM events WHERE work=? AND rev=? AND
        kind IN ('instance.claimed','review.receipt_lost','review.deferred','work.error','thread.bound',
        'turn.dispatch','turn.accepted','turn.recovered','work.end','work.checked') ORDER BY seq",
    )?;
    let mut rows = statement.query(params![r.id, r.rev])?;
    let mut deferred = false;
    let mut next = |kind: &str| -> Result<(i64, Value)> {
        let row = rows.next()?.context("缺少审查准备事件")?;
        let observed = row.get::<_, String>(1)?;
        if kind == "review.receipt_lost" && observed == "review.deferred" {
            deferred = true;
        } else {
            ensure!(observed == kind, "审查已启动或领取顺序不符");
        }
        Ok((
            row.get(0)?,
            serde_json::from_str(&row.get::<_, String>(2)?)?,
        ))
    };
    let (claim_seq, claim) = next("instance.claimed")?;
    let (lost_seq, lost) = next("review.receipt_lost")?;
    let (error_seq, failed) = next("work.error")?;
    ensure!(
        rows.next()?.is_none()
            && claim["phase"] == "starting"
            && claim["instance"] == r.instance
            && lost["binding"] == key
            && failed["sent"] == false
            && failed["status"] == "failed"
            && failed["error"] == r.error,
        "未能核实审查在发送前中断"
    );
    if deferred {
        let epoch = lost["epoch"].as_u64().context("缺暂停决定版")?;
        let resumed: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM mission_log WHERE mission=?
            AND json_extract(body,'$.event')='resumed' AND json_extract(body,'$.phase')='reviewing'
            AND json_extract(body,'$.epoch')>?)",
            params![m.id, epoch],
            |r| r.get(0),
        )?;
        ensure!(epoch < m.epoch && resumed, "未恢复本次暂停");
    }
    let mut statement = c.prepare(
        "SELECT body FROM mission_log WHERE mission=? AND
        json_extract(body,'$.event') IN ('reviewing','review_report','verification.read',
        'working','blocked','ready','delivered','verifying','verification.prepare_interrupted',
        'verification.interrupted','verification.recovered') ORDER BY seq DESC LIMIT 2",
    )?;
    let mut rows = statement.query([&m.id])?;
    let mut event = || -> Result<Value> {
        let row = rows.next()?.context("缺少原始送审记录")?;
        Ok(serde_json::from_str(&row.get::<_, String>(0)?)?)
    };
    let stop = if blocked { Some(event()?) } else { None };
    let start = event()?;
    let begin = &start["data"]["detail"];
    ensure!(
        start["phase"] == "reviewing"
            && start["event"] == "reviewing"
            && begin["work"] == r.id
            && begin["seq"] == lead.candidate_seq
            && begin["attempt"] == m.attempt,
        "不是此候选的原送审记录"
    );
    let binding = json!({"identity":key,"claim":claim_seq,"loss":lost_seq,"failure":error_seq,"deferred":deferred,
        "reason":lost["reason"],"sha256":hash(json!([start,claim,lost,failed]).to_string())});
    if let Some(stop) = stop {
        ensure!(
            stop["event"] == "verification.prepare_interrupted"
                && stop["phase"] == "blocked"
                && stop["data"]["binding"] == binding
                && stop["data"]["reason"] == m.reason,
            "非本次审查准备中断"
        );
    }
    Ok(binding)
}

// Only the old driver's terminal, provably unsent pause can go through
// automatic recovery. Give it a new Work and thus a fresh review directory.
pub(in crate::mission) fn resume_deferred(
    c: &Connection,
    m: &mut Mission,
    w: &Work,
    packet: &Value,
) -> Result<bool> {
    let Ok(key) = failure(c, m, w, false) else {
        return Ok(false);
    };
    if key["deferred"] != true {
        return Ok(false);
    }
    if store::paused(c)? {
        return Ok(true);
    }
    ensure!(
        packet["ready"] == true
            && packet["reviewBasis"] == m.basis
            && flow::retry_blocker(c, m, w)?.is_null(),
        "暂停后的审查仍有阻塞"
    );
    clearance::recheck_basis(c, w, &m.basis)?;
    peer::verify_attached(m, w)?;
    passed(c, m, w)?;
    log(c, m, "verification.review_resumed", key)?;
    flow::start_review(c, m, w)?;
    Ok(true)
}

pub(super) fn interrupt(c: &Connection, m: &mut Mission, error: &anyhow::Error) -> Result<bool> {
    let lead = store::load(c, &m.lead)?;
    let Ok(binding) = failure(c, m, &lead, false) else {
        return Ok(false);
    };
    let cause = if binding["deferred"] == true {
        if !error.is::<review::ReceiptCheck>() {
            return Ok(false);
        }
        clean(&clip(&format!("暂停恢复后核对失败：{error:#}"), 1200))
    } else {
        text(&binding, "reason").to_owned()
    };
    m.phase = "blocked".into();
    m.epoch += 1;
    m.reason = format!(
        "审查准备时复验凭据中断，未发送。恢复原件后可同版送审：{}",
        cause
    );
    log(
        c,
        m,
        "verification.prepare_interrupted",
        json!({"binding":binding,"reason":m.reason}),
    )?;
    Ok(true)
}

pub(super) fn held(c: &Connection, m: &Mission, w: &Work) -> Result<Value> {
    ensure!(
        m.phase == "blocked" && !store::paused(c)? && flow::retry_blocker(c, m, w)?.is_null(),
        "请先核清审查准备或其他阻塞"
    );
    failure(c, m, w, true)
}

pub(super) fn resume(
    c: &Connection,
    m: &mut Mission,
    w: &Work,
    q: &Value,
    checked: &Value,
) -> Result<()> {
    let binding = held(c, m, w)?;
    ensure!(
        binding == checked["prepareReview"] && q["seq"] == w.candidate_seq,
        "送审恢复期间已换版"
    );
    clearance::recheck_basis(c, w, &m.basis)?;
    peer::verify_attached(m, w)?;
    check_record(c, m, w, "passed")?;
    log(
        c,
        m,
        "verification.prepare_recovered",
        json!({"binding":binding,"op":q["op"]}),
    )?;
    // Assign a new, unbound role through the ordinary activation path.
    // The failed Work remains terminal; no turn or verdict is inherited.
    flow::start_review(c, m, w)
}
