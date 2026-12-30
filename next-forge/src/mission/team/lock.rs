//! A staffing obligation is created by the scheduler, never by a lead tool.
//! The mission serial transaction covers the boundary, invite and ledger together.
use super::*;

// Calibrated against the nine historical small jobs. This is a telemetry
// threshold only. Crossing it may not buy a model turn or interrupt anyone.
pub(super) const OBSERVE_MS: i64 = 180_000;

pub(super) fn observe_now(c: &Connection, m: &Mission, w: &Work) -> Result<bool> {
    let t = m.team.as_ref().unwrap();
    if !t.v2
        || m.phase != "working"
        || t.stage != "working"
        || w.status != "running"
        || t.tier != 1
        || t.initial != 1
        || t.notified != 0
        || !t.observation.is_null()
    {
        return Ok(false);
    }
    Ok(t.active_ms(c, m, now())? >= OBSERVE_MS)
}

fn crossing(report: &Value, mut remaining: i64) -> Option<i64> {
    if remaining <= 0 {
        return None;
    }
    for span in report["intervals"].as_array()? {
        let a = span[0].as_i64()?;
        let b = span[1].as_i64()?;
        if remaining <= b - a {
            return Some(a + remaining);
        }
        remaining -= b - a;
    }
    None
}

fn observe(c: &Connection, m: &mut Mission, w: &Work) -> Result<bool> {
    if !observe_now(c, m, w)? {
        return Ok(false);
    }
    let t = m.team.as_ref().unwrap();
    let at = now();
    let report = policy::timing(c, m, &t.ids(), at)?;
    let time = t.active_ms(c, m, at)?;
    let data = json!({"at":at,"crossedAt":crossing(&report,t.baseline+OBSERVE_MS-t.carried),
        "thresholdMs":OBSERVE_MS,"leadRev":w.rev,"timeMs":time,"wallMs":report["wallMs"],
        "partial":report["partial"],"turns":t.used.len(),"nextThresholdMs":t.threshold(),
        "remainingMs":(t.threshold()-time).max(0),"action":"recordOnly"});
    log(c, m, "team.observed", data.clone())?;
    m.team.as_mut().unwrap().observation = data;
    Ok(true)
}

// This input comes only from clearance::review on a sealed candidate. Neither
// free text nor a worker-supplied test exit code can purchase a conversation.
pub(in crate::mission) fn failed_gate(
    c: &Connection,
    m: &mut Mission,
    w: &Work,
    gate: &Value,
) -> Result<bool> {
    let Some(t) = m.team.as_ref().filter(|t| t.v2 && t.stage == "working") else {
        return Ok(false);
    };
    if w.status != "review" || t.last_gate["rev"] == w.rev || w.digest.is_empty() {
        return Ok(false);
    }
    let keys: Vec<Value> = gate["checks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|k| k["pass"] == false && k["path"].is_string() && k["present"].is_boolean())
        .map(|k| json!({"path":k["path"],"present":k["present"],"expected":k["expected"]}))
        .collect();
    if keys.is_empty() {
        return Ok(false);
    }
    let last = &t.last_gate;
    let repeat = last["rev"].as_u64().is_some_and(|r| r + 1 == w.rev as u64)
        && last["digest"] != w.digest
        && last["fixes"]
            .as_u64()
            .is_some_and(|f| f + 1 == m.fixes as u64);
    let same: Vec<&Value> = keys
        .iter()
        .filter(|key| {
            repeat
                && last["keys"]
                    .as_array()
                    .is_some_and(|list| list.contains(key))
        })
        .collect();
    let now = now();
    let mark =
        json!({"rev":w.rev,"seq":w.candidate_seq,"digest":w.digest,"keys":keys,"fixes":m.fixes});
    let due = if same.is_empty() {
        None
    } else {
        Some(
            json!({"id":id(),"stage":"pending","source":"evidence","at":now,"epoch":m.epoch,
            "leadRev":w.rev,"tier":t.tier,"reason":"修正后同一强制验收项再次失败",
            "thresholdMs":t.notified+t.threshold(),"timeMs":t.active_ms(c,m,now)?,
            "previous":last,"current":mark,"failed":same}),
        )
    };
    log(c, m, "team.preflight", mark.clone())?;
    m.team.as_mut().unwrap().last_gate = mark;
    if let Some(event) = due {
        log(c, m, "team.due", event.clone())?;
        m.team.as_mut().unwrap().obligation = event;
        return advance(c, m, w);
    }
    Ok(false)
}

pub(super) fn correctable(t: &Team, w: &Work) -> bool {
    w.status == "done"
        || (t.v2
            && w.status == "review"
            && t.obligation["source"] == "evidence"
            && t.obligation["leadRev"] == w.rev
            && t.obligation["current"]["digest"] == w.digest)
}

pub(super) fn snapshot(c: &Connection, work: &Work) -> Result<Option<String>> {
    Ok(c.query_row(
        "SELECT json_extract(body,'$.digest') FROM events WHERE work=? AND rev=?
        AND kind='team.snapshot' AND json_extract(body,'$.instance')=? ORDER BY seq DESC LIMIT 1",
        params![work.id, work.rev, work.instance],
        |r| r.get(0),
    )
    .optional()?)
}

pub(super) fn due(c: &Connection, m: &Mission, w: &Work) -> Result<bool> {
    let t = m.team.as_ref().unwrap();
    let ordinary_handoff = t.stage == "handoff" && !t.incoming();
    if !t.v2 || m.phase != "working" || (t.stage != "working" && !ordinary_handoff) {
        return Ok(false);
    }
    if t.obligation["stage"] == "pending" {
        return Ok(!ordinary_handoff && t.pending.is_empty());
    }
    if !matches!(
        w.status.as_str(),
        "starting" | "queued" | "running" | "done"
    ) {
        return Ok(false);
    }
    let now = now();
    let (elapsed, missing) = policy::effective(c, m, &t.ids(), now)?;
    let time = (elapsed - t.baseline).max(0).saturating_add(t.carried);
    let checked = t.obligation["partial"] == true
        && t.obligation["leadRev"] == w.rev
        && t.obligation["stage"] == "resolved"
        && t.obligation["proof"].is_string();
    Ok(time >= t.notified + t.threshold()
        || (!ordinary_handoff && missing && w.status == "done" && !checked))
}

fn escalate(c: &Connection, m: &mut Mission, reason: &str) -> Result<()> {
    let t = m.team.as_mut().unwrap();
    t.set("escalated", reason);
    let record = t.obligation.clone();
    log(
        c,
        m,
        "team.escalated",
        json!({"reason":reason,"obligation":record}),
    )
}

pub(super) fn register(
    c: &Connection,
    m: &mut Mission,
    w: &Work,
    at: i64,
    elapsed: i64,
) -> Result<()> {
    let t = m.team.as_ref().unwrap();
    if t.obligation["stage"] != "pending" {
        let report = policy::timing(c, m, &t.ids(), at)?;
        let reached = crossing(&report, t.baseline + t.notified + t.threshold() - t.carried);
        let partial = report["partial"] == true && elapsed < t.notified + t.threshold();
        let event = json!({"id":id(),"source":if partial {"evidence"}else{"timer"},
            "at":at,"stage":"pending","epoch":m.epoch,"leadRev":w.rev,"tier":t.tier,
            "crossedAt":reached,"delayMs":reached.map(|v|at.saturating_sub(v)),
            "wallMs":report["wallMs"],"clockHasGaps":report["partial"],
            "thresholdMs":t.notified+t.threshold(),"timeMs":elapsed,"partial":partial,
            "reason":"到达独立检查点，由平台安排，不等待施工者申请"});
        log(c, m, "team.due", event.clone())?;
        let t = m.team.as_mut().unwrap();
        t.obligation = event;
        if !partial {
            t.notified += t.threshold();
        }
    }
    Ok(())
}

pub(super) fn advance(c: &Connection, m: &mut Mission, w: &Work) -> Result<bool> {
    if !due(c, m, w)? {
        return observe(c, m, w);
    }
    let at = now();
    let elapsed = m.team.as_ref().unwrap().active_ms(c, m, at)?;
    register(c, m, w, at, elapsed)?;
    if m.team.as_ref().unwrap().stage == "handoff" {
        // Keep the pending job, without invalidating an incumbent's open
        // receipt. The commit transaction dispatches it on the new roster.
        return Ok(true);
    }
    let t = m.team.as_ref().unwrap();
    if !t.pending.is_empty() && (!t.can_invite(m, w) || t.obligation["partial"] == true) {
        return Ok(true);
    }
    if t.obligation["partial"] == true {
        escalate(
            c,
            m,
            "工时证据不完整，须由实际控制者核查，暂缓新增对话与封存",
        )?;
        return Ok(true);
    }
    let why = if t.obligation["source"] == "evidence" {
        "同一强制验收项在修正后再次失败，须先独立核查"
    } else {
        "平台时间锁已触发，独立核对当前目标、施工成果和剩余实际工作"
    };
    if t.can_invite(m, w) {
        transition::invite(c, m, w, why, true)?;
        // This notification reports a committed decision. It does not ask for consent.
        if w.status != "review" {
            transition::tell(
                c,
                m,
                w,
                "Forge 已按时间锁派出独立审计。请在当前安全步骤结束后保留现场，暂停继续改写，简短报告进度、剩余工作和当前判断，结束本轮以便核对同一版成果。不要轮询或自行派人，届时平台将按审计结果接续。",
            )?;
        }
    } else {
        let reason = t.invite_reason(m, w);
        let mut inspector = None;
        for (i, p) in t.members.iter().enumerate().skip(1) {
            if p.role != "inspector"
                || p.receipt["role"] != "inspector"
                || !p.first.is_null()
                || p.receipt["status"] != "clear"
                || p.receipt["work"] != p.work
            {
                continue;
            }
            let job = store::load(c, &p.work)?;
            if job.status != "done" || job.thread.is_empty() || p.receipt["thread"] != job.thread {
                continue;
            }
            // A former contributor cannot become independent by changing hats.
            let involved: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM mission_log WHERE mission=? AND
                json_extract(body,'$.event')='team.receipt' AND json_extract(body,'$.data.work')=?
                AND json_extract(body,'$.data.role') IN ('builder','lead','controller'))",
                params![m.id, p.work],
                |r| r.get(0),
            )?;
            if !involved {
                inspector = Some(i);
                break;
            }
        }
        if let Some(i) =
            inspector.filter(|_| t.room(m, 2) && !m.needs_answer && m.question_stop.is_null())
        {
            let t = m.team.as_mut().unwrap();
            let member = &mut t.members[i];
            transition::again(
                c,
                member,
                "常规名额已满。使用已有上下文，仅核对未参与过的分支。若无法独立复核或存在问题，务必以 risk 报告，不得自签。",
            )?;
            if w.mode == "copy" {
                let mut job = store::load(c, &member.work)?;
                job.path = job
                    .dir()
                    .join(format!("snapshot-{}", job.rev))
                    .display()
                    .to_string();
                store::save(c, &mut job)?;
            }
            t.obligation["work"] = json!(member.work);
            t.obligation["context"] = json!("existing");
            t.obligation["queuedAt"] = json!(now());
            t.pending = vec![i];
            t.set("internal", "在队检查者对未参与分支复核，保留已有上下文");
            log(c, m, "team.internal", json!({"reason":reason,"index":i}))?;
        } else {
            escalate(
                c,
                m,
                &format!("{reason}。没有可接续的独立复核者，须由外部实际控制者提供独立核查依据"),
            )?;
        }
        transition::tell(
            c,
            m,
            w,
            "Forge 已锁定一项独立复核。请保留现场、停止受影响的动作，结束本轮。不能自行放行。",
        )?;
    }
    Ok(true)
}

// A new copy is staged for every turn, including a re-check on the same thread.
// Recheck if the current completed version differs from the entry snapshot.
pub(super) fn stale(c: &Connection, m: &mut Mission, w: &Work) -> Result<bool> {
    let t = m.team.as_ref().unwrap();
    if !t.v2 || t.stage != "audit" || w.mode != "copy" {
        return Ok(false);
    }
    if !flow::terminal(w) {
        return Ok(true);
    }
    if !matches!(text(&t.audit, "outcome"), "local" | "route" | "clear") {
        return Ok(false);
    }
    let basis = text(&t.audit, "snapshot");
    let comparable = correctable(t, w) && !w.digest.is_empty() && !basis.is_empty();
    if comparable && w.digest == basis {
        return Ok(false);
    }
    if !comparable || !t.room(m, 3) || t.recheck {
        let t = m.team.as_mut().unwrap();
        t.pending.clear();
        // Preserve the old report in history only. A negative result on an
        // outdated file must not trigger a paid correction on the new file.
        t.audit = Value::Null;
        t.auto = false;
        t.correction = "原入场快照已经变化，须先补足同版证据".into();
        t.set(
            "correction",
            "审计后版本已变，当前未放行，须核对差异并重新复核",
        );
        return Ok(true);
    }
    let delta = format!(
        "入场快照 {basis} 与当前提交 {} 不同。核对当前目录新版的变动、反例和剩余需要，重新出具审计结论。",
        w.digest
    );
    let t = m.team.as_mut().unwrap();
    let i = t.pending[0];
    // All incumbent receipts have been certified by complete. Only the
    // incoming auditor must submit another report for the new snapshot.
    t.pending = vec![i];
    transition::again(c, &mut t.members[i], &delta)?;
    t.recheck = true;
    t.audit = Value::Null;
    t.correction = delta;
    t.set("audit", "提交版本已发生变化，原人复核实际差异");
    log(c, m, "team.delta", json!({"rev":w.rev,"digest":w.digest}))?;
    Ok(true)
}

pub(super) fn correct(c: &Connection, m: &mut Mission, w: &Work) -> Result<bool> {
    let t = m.team.as_ref().unwrap();
    if !t.v2
        || !t.auto
        || t.stage != "correction"
        || !correctable(t, w)
        || t.conflict
        || !matches!(text(&t.audit, "outcome"), "route" | "local")
        || m.needs_answer
        || !m.question_stop.is_null()
    {
        return Ok(false);
    }
    if let Err(e) = t.can_correct(m) {
        let t = m.team.as_mut().unwrap();
        t.auto = false;
        let reason = format!("审计已确认问题，修正须外部裁定。{e}");
        t.set("correction", &reason);
        log(
            c,
            m,
            "team.correction_blocked",
            json!({"reason":reason,"fixes":m.fixes}),
        )?;
        return Ok(true);
    }
    let decision = json!({"decision":"correct","teamVersion":t.version,
        "reason":"按原授权复现审计反例并修正，核对相邻正常样本，不能扩大范围。未完的其他工作保留至复核后。"});
    transition::change(c, m, w, &decision)?;
    log(
        c,
        m,
        "team.auto_correct",
        json!({"leadRev":w.rev,"fixes":m.fixes}),
    )?;
    Ok(true)
}
