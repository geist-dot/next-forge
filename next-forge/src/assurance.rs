//! Reproducible, optional release precondition. Verifies local evidence only.
//! Release, application and recovery keep their independent file checks.
use crate::{store::Work, *};
use anyhow::Context;
use forge_observer::archive::Reader;
use rusqlite::params;
fn list(v: &Value) -> Result<&[Value]> {
    v.as_array().map(Vec::as_slice).context("证据结构缺失")
}

pub(crate) fn inspect(id: &str, rev: u64) -> Result<Value> {
    let (w, audit, view) = {
        let mut conn = store::db()?;
        let db = conn.transaction()?;
        let w = store::load(&db, id)?;
        ensure!(
            w.rev == rev
                && !w.digest.is_empty()
                && w.writable()
                && matches!(
                    w.status.as_str(),
                    "done" | "publishing" | "review" | "released"
                ),
            "请指定已完成并已测量的当前轮次"
        );
        let audit = monitor::audit(&db, &w)?;
        let view = calls::snapshot(&db, &json!({"id":id,"rev":rev,"fresh":true}))?;
        ensure!(
            view["source"]["state"] == "continuous"
                && view["source"]["lastChecksum"] == audit.tail
                && view["issues"] == 0
                && list(&view["unavailableBlocks"])?.is_empty(),
            "来源不连续、关联异常或公开内容损坏"
        );
        let prepared: String = db.query_row(
            "SELECT body FROM events WHERE work=? AND rev=? AND kind='context.prepared'",
            params![id, rev],
            |r| r.get(0),
        )?;
        let prepared: Value = serde_json::from_str(&prepared)?;
        ensure!(
            prepared["promptSha256"] == hash(&w.prompt)
                && prepared["profileSha256"] == hash(&w.profile)
                && prepared["references"] == json!(w.references),
            "已装配的任务与当前工作不一致"
        );
        let documents = report::documents(&db, &w)?;
        let input = driver::user_text(&w, &documents);
        ensure!(
            prepared["inputSha256"] == hash(input)
                && [false, true].into_iter().any(|integrated| {
                    prepared.get("integrated").is_none_or(|v| *v == integrated)
                        && prepared["developerSha256"]
                            == hash(driver::developer_text(&w, integrated))
                }),
            "无法由原始委托与复审文档重建模型输入"
        );
        let inputs = list(&view["inputs"])?;
        let mut cmds = db.prepare(
            "SELECT op,value,state FROM commands WHERE work=? AND rev=? AND kind='steer'",
        )?;
        let mut sent = cmds.query(params![id, rev])?;
        let mut expected = 2;
        while let Some(row) = sent.next()? {
            let op: String = row.get(0)?;
            let digest = hash(row.get::<_, String>(1)?);
            ensure!(
                row.get::<_, String>(2)? == "ack"
                    && inputs
                        .iter()
                        .any(|s| s["kind"] == "steer" && s["op"] == op && s["sha256"] == digest),
                "存在未确认的补充输入"
            );
            expected += 1;
        }
        ensure!(
            inputs.len() == expected
                && inputs[0]["kind"] == "profile"
                && inputs[1]["kind"] == "task",
            "输入清单缺失或重复"
        );
        for s in inputs {
            ensure!(!list(&s["matches"])?.is_empty(), "存在未核到本地编码的输入");
        }
        (w, audit, view)
    };
    let requests = list(&view["requests"])?;
    ensure!(!requests.is_empty(), "本轮没有模型请求记录");
    for request in requests {
        let items = list(&request["context"]["items"])?;
        ensure!(
            request["response"] == "completed"
                && request["context"]["complete"] == true
                && request["idConflict"] != true
                && request["streamOpened"] != false
                && items.len() >= 2
                && items
                    .iter()
                    .all(|s| matches!(text(s, "state"), "encoded" | "referenced")),
            "请求 #{} 未完成或上下文未全部核实",
            request["source"]
        );
    }
    // Release the WAL read snapshot before potentially long DPAPI operations.
    let mut bytes = 0u64;
    for receipt in &audit.receipts {
        Reader::open(&w.dir(), &audit.instance, receipt)
            .context("归档缺失或索引损坏")?
            .verify()
            .context("归档逐页复核失败")?;
        bytes += receipt.bytes;
    }
    let mut result = json!({"version":1,"id":id,"rev":rev,"digest":w.digest,
        "projectSha256":hash(&w.project),"mode":w.mode,"instance":audit.instance,"sourceRecords":audit.records,"lastChecksum":audit.tail,
        "requestCount":requests.len(),"inputCount":list(&view["inputs"])?.len(),
        "inputsSha256":hash(view["inputs"].to_string()),"contextSha256":hash(view["requests"].to_string()),
        "streams":audit.receipts.len(),"sourceBytes":bytes,"reviewCalls":list(&view["calls"])?.iter().filter(|c|c["needsReview"]==true).count()});
    if let Some(scope) = &w.change_scope {
        result["scopeSha256"] = json!(scope.fingerprint());
    }
    if let Some(r) = &w.release_rules {
        result["rulesSha256"] = json!(r.fingerprint());
    }
    result["token"] = json!(hash(result.to_string()));
    Ok(result)
}

pub(crate) fn enforce(w: &Work) -> Result<Value> {
    let proof = inspect(&w.id, w.rev)?;
    ensure!(
        proof["token"] == w.evidence_token && proof["digest"] == w.digest,
        "交付证据凭证已失效，请重新核查"
    );
    Ok(proof)
}
