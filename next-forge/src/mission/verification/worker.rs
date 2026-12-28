use super::*;
pub(crate) fn waiting(c: &Connection) -> Result<bool> {
    Ok(!store::paused(c)?
        && c.query_row(
            "SELECT EXISTS(SELECT 1 FROM missions WHERE phase='verifying')
        OR EXISTS(SELECT 1 FROM verification_runs WHERE state='running')",
            [],
            |r| r.get::<_, bool>(0),
        )?)
}
pub(crate) fn drive() {
    if let Err(e) = one() {
        let _ = fs::write(
            root().join("verification-error.txt"),
            clean(&format!("{e:#}")),
        );
    }
}
fn one() -> Result<()> {
    // One permit across all threads/hosts. Released by the OS on crash.
    let lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(root().join("verifier.lock"))?;
    if lock.try_lock().is_err() {
        return Ok(());
    }
    let c = store::db()?;
    // A running row with no host permit must never be launched again.
    let orphan: Option<(String, String)> = c
        .query_row(
            "SELECT mission,id FROM verification_runs WHERE state='running' LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((mid, attempt)) = orphan {
        record(
            &mid,
            &attempt,
            json!({"state":"unknown","reason":"主机中断，缺少持久退出确认；重验前将核对进程、租约和清理登记"}),
        )?;
        return Ok(());
    }
    let Some(m) = c
        .prepare("SELECT id,phase,body FROM missions WHERE phase='verifying' ORDER BY updated")?
        .query_map([], scheduling_row)?
        .find_map(|r| r.transpose())
        .transpose()?
    else {
        return Ok(());
    };
    if let Err(e) = work(&c, &m) {
        store::tx(|tx| {
            let mut now = load(tx, &m.id)?;
            if now.phase == "verifying" && now.attempt == m.attempt {
                flow::shift(
                    tx,
                    &mut now,
                    "blocked",
                    &clean(&clip(&format!("复验不可验证：{e:#}"), 1200)),
                    json!({"attempt":m.attempt}),
                )?;
                save(tx, &mut now)?;
            }
            Ok(())
        })?;
    }
    Ok(())
}

pub(in crate::mission) fn record(mid: &str, attempt: &str, result: Value) -> Result<()> {
    store::tx(|c| {
        let raw: String = c.query_row(
            "SELECT ticket FROM verification_runs WHERE id=? AND mission=?",
            params![attempt, mid],
            |r| r.get(0),
        )?;
        let t: Value = serde_json::from_str(&raw)?;
        let state = text(&result, "state");
        ensure!(c.execute("UPDATE verification_runs SET state=?,result=? WHERE id=? AND mission=? AND state='running'",
            params![state,result.to_string(),attempt,mid])?==1,"复验已结束");
        let m = load(c, mid)?;
        log(
            c,
            &m,
            "verification.result",
            json!({"attempt":attempt,"seq":t["seq"],"digest":t["digest"],
            "state":state,"reason":result["reason"],"run":result["receipt"]["run"],
            "sha256":hash(json!([t,result]).to_string()),"current":m.attempt==attempt && m.phase=="verifying"}),
        )
    })
}
fn work(c: &Connection, m: &Mission) -> Result<()> {
    let w = store::load(c, &m.lead)?;
    let (state, t, result) = current(c, m, &w)?;
    if state == "pending" {
        let claimed = store::tx(|tx| {
            let mut now = load(tx, &m.id)?;
            if now.phase != "verifying" || now.serial != m.serial || store::paused(tx)? {
                return Ok(false);
            }
            ensure!(tx.execute("UPDATE verification_runs SET state='running' WHERE id=? AND state='pending' AND ticket=?",
                params![m.attempt,t.to_string()])?==1,"复验已领取");
            log(tx, m, "verification.claimed", t.clone())?;
            now.reason = "受管复验进行中".into();
            save(tx, &mut now)?;
            Ok(true)
        })?;
        if !claimed {
            return Ok(());
        }
        let outcome = preflight(c, m, &w)
            .and_then(|_| host::launch(c, m, &w, &t))
            .unwrap_or_else(
                |e| json!({"state":"unavailable","reason":clean(&clip(&format!("{e:#}"),1200))}),
            );
        return record(&m.id, &m.attempt, outcome);
    }
    let receipt = if matches!(&*state, "passed" | "failed") {
        preflight(c, m, &w)?;
        check_record(c, m, &w, &state)?
    } else {
        Value::Null
    };
    store::tx(|tx| {
        let mut now = load(tx, &m.id)?;
        if now.phase != "verifying" || now.serial != m.serial || store::paused(tx)? {
            return Ok(());
        }
        let lead = store::load(tx, &now.lead)?;
        ensure!(
            current(tx, &now, &lead)? == (state.clone(), t.clone(), result.clone()),
            "复验已被替换"
        );
        if !receipt.is_null() {
            clearance::recheck_basis(tx, &lead, &now.basis)?;
            peer::verify_attached(&now, &lead)?;
            ensure!(lead.status == "review", "候选已过期");
        }
        match state.as_str() {
            "passed" => flow::start_review(tx, &mut now, &lead)?,
            "failed" if now.fixes < now.limit => {
                let feedback = json!({"source":"verification","rev":lead.rev+1,"seq":lead.candidate_seq,
                   "digest":lead.digest,"attempt":now.attempt,"run":receipt["receipt"]["run"],
                   "sha256":receipt["sha256"],"facts":receipt["receipt"]["reason"],
                   "logSha256":receipt["receipt"]["logSha256"],"reviewBasis":now.basis});
                log(tx, &now, "verification.repair", feedback.clone())?;
                flow::retry(
                    tx,
                    &mut now,
                    &lead,
                    "独立复验发现可修缺陷。先读取 forge_mission_context 的 verificationFeedback（机器事实，不是审查意见），核对受测对象与事实后修复。",
                    true,
                    None,
                    feedback,
                )?;
            }
            "failed" => flow::shift(
                tx,
                &mut now,
                "blocked",
                "独立复验失败，返工额度耗尽",
                receipt,
            )?,
            _ => flow::shift(
                tx,
                &mut now,
                "blocked",
                text(&result, "reason"),
                json!({"attempt":m.attempt}),
            )?,
        }
        save(tx, &mut now)
    })
}
