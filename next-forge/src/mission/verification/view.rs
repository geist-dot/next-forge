use super::*;

fn active(c: &Connection, m: &Mission, w: &Work) -> Result<Value> {
    if !selected(c, m)? {
        return Ok(Value::Null);
    }
    if m.attempt.is_empty() {
        return Ok(json!({"state":"waiting","reason":"等待封存候选"}));
    }
    let (state, t, result) = current(c, m, w)?;
    if matches!(&*state, "passed" | "failed") {
        ensure!(flow::proof(c, w)?["reviewBasis"] == m.basis, "候选已过期");
        peer::verify_attached(m, w)?;
        if state == "passed" {
            passed(c, m, w)?;
        } else {
            check_record(c, m, w, &state)?;
        }
    }
    Ok(json!({"state":state,"reason":result["reason"],"ticket":t,
        "exit":result["exit"],"pid":result["pid"],"receipt":result["receipt"]}))
}

pub(in crate::mission) fn present(c: &Connection, m: &Mission, w: &Work, v: &mut Value) {
    let mut item = active(c, m, w)
        .unwrap_or_else(|e| json!({"state":"unavailable","reason":clean(&format!("{e:#}"))}));
    if item.is_null() {
        return;
    }
    if item["state"] == "unavailable" && !m.reviewer.is_empty() {
        v["extension"] = Value::Null;
        if v["help"]["kind"] == "review" {
            v["help"]["canAnswer"] = json!(false);
        }
    }
    let past = (|| -> Result<Vec<Value>> {
        let mut st=c.prepare("SELECT id,state,ticket,result FROM verification_runs WHERE mission=? AND id<>? ORDER BY rowid")?;
        let mut rows = st.query(params![m.id, m.attempt])?;
        let mut data = vec![];
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let t: Value = serde_json::from_str(&row.get::<_, String>(2)?)?;
            let r: Value = serde_json::from_str(&row.get::<_, String>(3)?)?;
            data.push(
                json!({"ticket":t,"state":row.get::<_,String>(1)?,"result":r,"path":folder(&id)?}),
            );
        }
        Ok(data)
    })();
    item["history"] = json!(past.unwrap_or_default());
    if m.repair_feedback["source"] == "verification" {
        item["feedback"] = m.repair_feedback.clone();
    }
    item["attempt"] = json!(m.attempt);
    item["plan"] = m.verification.clone();
    if let Ok(path) = folder(&m.attempt) {
        item["path"] = json!(path)
    }
    let label = match text(&item, "state") {
        "pending" | "waiting" => "待验",
        "running" => "运行中",
        "failed" => "真实失败",
        "passed" => "通过",
        "unknown" => "结果未知",
        _ => "不可验证",
    };
    let next = match text(&item, "state") {
        _ if m.phase == "cancelled" => "已取消，不推进".to_owned(),
        _ if m.phase == "paused" => "暂停中，恢复后重核".into(),
        _ if m.phase == "blocked"
            && !m.reviewer.is_empty()
            && m.verdict.is_null()
            && preparation::held(c, m, w).is_ok() =>
        {
            format!(
                "审查尚未发送。恢复本次原件后同版送审：forge mission reverify {} --epoch {} --seq {} --attempt {} --confirm",
                m.id, m.epoch, w.candidate_seq, m.attempt
            )
        }
        _ if m.phase == "blocked"
            && !m.reviewer.is_empty()
            && !m.verdict.is_null()
            && review::held(c, m, w).is_ok() =>
        {
            format!(
                "恢复本次原件后接续原审查：forge mission reverify {} --epoch {} --seq {} --attempt {} --confirm",
                m.id, m.epoch, w.candidate_seq, m.attempt
            )
        }
        _ if m.phase == "blocked"
            && m.reviewer.is_empty()
            && m.reason.starts_with("复验不可验证：")
            && matches!(text(&item, "state"), "passed" | "failed") =>
        {
            format!(
                "已找回原件，重新核对：forge mission reverify {} --epoch {} --seq {} --attempt {} --confirm",
                m.id, m.epoch, w.candidate_seq, m.attempt
            )
        }
        "unknown" | "unavailable"
            if !m.attempt.is_empty()
                && ((m.phase == "ready"
                    && committed(c, m, w, "passed")
                        .and_then(|proof| review::verified(c, m, w, &proof))
                        .is_ok())
                    || (m.phase == "blocked" && m.reviewer.is_empty())) =>
        {
            format!(
                "核清后重验：forge mission reverify {} --epoch {} --seq {} --attempt {} --confirm",
                m.id, m.epoch, w.candidate_seq, m.attempt
            )
        }
        "unknown" | "unavailable" => "请核对原件、工具及收据；无有效凭据不交还".into(),
        "failed" => "本版禁止交还，按返工预算处理".into(),
        "passed" => "仍以独立审查及主控验收为准".into(),
        _ if item["feedback"].is_object() => {
            format!("前版复验失败：{}", text(&item["feedback"], "facts"))
        }
        _ => "平台自动处理；引擎中断可重新打开工作台".into(),
    };
    item["summary"] = json!(format!(
        "独立复验 · {label} · {} / {} · 候选 {} {} · 尝试 {} · 运行 {} · {} {} · {}",
        text(&m.verification, "id"),
        text(&m.verification, "suite"),
        w.candidate_seq,
        w.digest,
        m.attempt,
        text(&item["receipt"], "run"),
        text(&item, "reason"),
        text(&item, "path"),
        next
    ));
    v["verification"] = item;
}
