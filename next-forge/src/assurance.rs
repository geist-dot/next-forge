//! Reproducible, optional release precondition. Verifies local evidence only.
//! Release, application and recovery keep their independent file checks.
use crate::{store::Work, *};
use anyhow::Context;
use forge_observer::archive::Reader;
use rusqlite::{Connection, params, types::ValueRef};

// A release token records a conclusion. To reuse a successful file audit,
// compare its SQLite inputs too, including the actual bytes of output blocks.
// Hash ordered rows incrementally, framing every value by type and length.
fn bind_rows(h: &mut Sha256, mut rows: rusqlite::Rows<'_>) -> Result<()> {
    while let Some(row) = rows.next()? {
        h.update(b"R");
        for i in 0..row.as_ref().column_count() {
            match row.get_ref(i)? {
                ValueRef::Null => h.update(b"N"),
                ValueRef::Integer(n) => {
                    h.update(b"I");
                    h.update(n.to_le_bytes());
                }
                ValueRef::Real(n) => {
                    h.update(b"F");
                    h.update(n.to_le_bytes());
                }
                value @ (ValueRef::Text(bytes) | ValueRef::Blob(bytes)) => {
                    h.update(if matches!(value, ValueRef::Text(_)) {
                        b"T"
                    } else {
                        b"B"
                    });
                    h.update((bytes.len() as u64).to_le_bytes());
                    h.update(bytes);
                }
            }
        }
    }
    h.update(b"E");
    Ok(())
}

// Only for evidence-bearing dependencies. Include the full round so that
// source selection, projection, prepared context and future event kinds all
// use the same boundary. Adopted documents are pinned by clearance itself.
pub(crate) fn database_binding(db: &Connection, w: &Work, proof: &Value) -> Result<String> {
    let mut h = Sha256::new();
    h.update(hash(serde_json::to_vec(w)?));
    let mut events = db.prepare_cached(
        "SELECT e.seq,e.kind,e.body,b.data FROM events e LEFT JOIN output_blocks b ON b.seq=e.seq
         WHERE e.work=? AND e.rev=? ORDER BY e.seq",
    )?;
    bind_rows(&mut h, events.query(params![w.id, w.rev])?)?;
    // Work.instance can already refer to publication. Audit reads the
    // process.started instance that was sealed in the evidence instead.
    let instance = proof["instance"].as_str().context("交付证据缺少施工代次")?;
    let mut origin =
        db.prepare_cached("SELECT n,checksum,event FROM core_feed WHERE instance=? ORDER BY n")?;
    bind_rows(&mut h, origin.query([instance])?)?;
    let mut steer = db.prepare_cached(
        "SELECT op,value,state FROM commands WHERE work=? AND rev=? AND kind='steer' ORDER BY n",
    )?;
    bind_rows(&mut h, steer.query(params![w.id, w.rev])?)?;
    Ok(hex(h.finalize()))
}

fn list(v: &Value) -> Result<&[Value]> {
    v.as_array().map(Vec::as_slice).context("证据结构缺失")
}

fn check_goal(w: &store::Work, prepared: &Value, inputs: &[Value]) -> Result<bool> {
    let structured = driver::goal::for_work(w)?.is_some();
    if structured {
        let digest = driver::goal::digest(w);
        ensure!(
            prepared["baseSha256"] == digest
                && inputs.get(2).is_some_and(|entry| entry["kind"] == "goal"
                    && entry["role"] == "developer"
                    && entry["sha256"] == digest),
            "受管工作缺少指定版本的 Forge Goal"
        );
    } else {
        ensure!(prepared.get("baseSha256").is_none(), "非结构化工作出现 Forge Goal 装配");
    }
    Ok(structured)
}

#[cfg(test)]
#[test]
fn goal_evidence_is_required_only_for_structured_missions() -> Result<()> {
    let mut w = store::Work {mission: "m".into(), duty: "lead".into(), ..Default::default()};
    let digest = driver::goal::GOAL_SHA256;
    let prepared = json!({"baseSha256":digest});
    let mut inputs = vec![json!({"kind":"profile"}), json!({"kind":"task"})];
    assert!(!check_goal(&w, &json!({}), &inputs)?);
    assert!(check_goal(&w, &prepared, &inputs).is_err());
    w.profile = "[NEXT-FORGE:small:controller]\n测试".into();
    assert!(check_goal(&w, &prepared, &inputs).is_err());
    inputs.push(json!({"kind":"goal","role":"developer","sha256":digest}));
    assert!(check_goal(&w, &prepared, &inputs)?);
    assert!(check_goal(&w, &json!({}), &inputs).is_err());
    assert!(check_goal(&w, &json!({"baseSha256":"other"}), &inputs).is_err());
    inputs[2]["role"] = json!("user");
    assert!(check_goal(&w, &prepared, &inputs).is_err());
    Ok(())
}

pub(crate) fn inspect(id: &str, rev: u64) -> Result<Value> {
    inspect_on(&store::db()?, id, rev)
}

fn inspect_on(db: &Connection, id: &str, rev: u64) -> Result<Value> {
    let (w, audit, view, with_goal) = {
        // A dispatch preflight must audit the very snapshot it fingerprints.
        // Standalone callers still get a private read transaction.
        let _read = db
            .is_autocommit()
            .then(|| db.unchecked_transaction())
            .transpose()?;
        let w = store::load(db, id)?;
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
        let audit = monitor::audit(db, &w)?;
        let view = calls::snapshot(db, &json!({"id":id,"rev":rev,"fresh":true}))?;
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
        let documents = report::documents(db, &w)?;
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
        let with_goal = check_goal(&w, &prepared, inputs)?;
        let mut expected = if with_goal { 3 } else { 2 };
        ensure!(prepared["libraryProfile"] == json!(w.library_profile.as_ref().map(|p| &p.entry)),
            "提示词方案与工作记录不一致");
        if let Some(base) = w.library_profile.as_ref().and_then(|p|p.base.as_ref()) {
            let digest = hash(base);
            ensure!(prepared["libraryBaseSha256"] == digest &&
                    inputs.get(2).is_some_and(|i| i["kind"]=="libraryBase" && i["sha256"]==digest),
                    "方案库基础指令不匹配");
            expected += 1;
        }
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
        (w, audit, view, with_goal)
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
                && (!with_goal || items.get(2).is_some_and(|entry| entry["kind"] == "goal"))
                && items
                    .iter()
                    .all(|s| matches!(text(s, "state"), "encoded" | "referenced")),
            "请求 #{} 未完成或上下文未全部核实",
            request["source"]
        );
    }
    // The private WAL read snapshot, if any, is released before DPAPI work.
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
    enforce_on(&store::db()?, w)
}

pub(crate) fn enforce_on(db: &Connection, w: &Work) -> Result<Value> {
    let proof = inspect_on(db, &w.id, w.rev)?;
    ensure!(
        proof["token"] == w.evidence_token && proof["digest"] == w.digest,
        "交付证据凭证已失效，请重新核查"
    );
    Ok(proof)
}
