//! A sealed candidate is immutable evidence, not permission to apply it.
//! Expensive verification happens before the short decision transaction.
//! The transaction compares the candidate, decision history and inbox again.
use crate::{
    store::{self, Work},
    *,
};
use anyhow::Context;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Rules {
    pub criteria: Vec<String>,
    // Keep the exact 0.8 JSON representation and policy hash for existing work.
    #[serde(default, skip_serializing_if = "is_false")]
    pub structured: bool,
    #[serde(default)]
    pub require_evidence: bool,
    #[serde(default)]
    pub files: Vec<FileRule>,
}
fn is_false(value: &bool) -> bool {
    !*value
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FileRule {
    pub path: String,
    pub present: bool,
    #[serde(default)]
    pub sha256: Option<String>,
}
impl Rules {
    pub fn parse(q: &Value) -> Result<Option<Self>> {
        let Some(raw) = q.get("releaseRules") else {
            return Ok(None);
        };
        let mut r: Self =
            serde_json::from_value(raw.clone()).context("请提供验收条件列表及明确的文件要求")?;
        ensure!(
            raw.to_string().len() <= 16384
                && (1..=16).contains(&r.criteria.len())
                && r.files.len() <= 64,
            "验收要求限 1 至 16 条，文件要求最多 64 项，合计不超过 16 KiB"
        );
        let mut seen = BTreeSet::new();
        for s in &mut r.criteria {
            *s = s.trim().to_owned();
            ensure!(
                !s.is_empty()
                    && s.len() <= 1024
                    && !s.chars().any(char::is_control)
                    && seen.insert(s.to_lowercase()),
                "验收条件须为不同的单行文本，每条不超过 1024 字节"
            );
        }
        seen.clear();
        for f in &mut r.files {
            f.path = scope::relative(&f.path).context("文件要求必须指定受管相对路径")?;
            ensure!(seen.insert(f.path.to_lowercase()), "文件要求存在重复路径");
            if let Some(h) = &mut f.sha256 {
                ensure!(
                    f.present && h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()),
                    "只可为需要存在的文件指定 SHA-256"
                );
                h.make_ascii_lowercase();
            }
        }
        Ok(Some(r))
    }
    pub fn fingerprint(&self) -> String {
        hash(json!(self).to_string())
    }
    fn require_findings(&self, findings: &Value) -> Result<()> {
        let answers = findings.as_array().context("请逐项填写验收结果")?;
        ensure!(
            answers.len() == self.criteria.len()
                && answers.iter().all(|s| s
                    .as_str()
                    .is_some_and(|t| !t.trim().is_empty() && t.len() <= 2048)),
            "每个验收条件都要有对应的结论，每条不超过 2048 字节"
        );
        Ok(())
    }
    // Ordered like the immutable criteria. Callers may echo the criterion to
    // detect reordered forms. File checks are computed separately by review().
    fn require_passes(&self, answers: &Value) -> Result<()> {
        let rows = answers
            .as_array()
            .context("需要逐项填写验收状态、实测结果和依据")?;
        ensure!(
            !self.criteria.is_empty() && rows.len() == self.criteria.len(),
            "需要按顺序核对全部 {} 项验收条件，收到 {} 项",
            self.criteria.len(),
            rows.len()
        );
        for (i, (criterion, row)) in self.criteria.iter().zip(rows).enumerate() {
            let index = i + 1;
            ensure!(
                row.as_object().is_some_and(|m| m.keys().all(|k| {
                    matches!(k.as_str(), "criterion" | "status" | "actual" | "evidence")
                })) && row.get("criterion").is_none_or(|s| s == criterion.as_str()),
                "第 {index} 项字段无效或与原验收条件不符，请核对「{criterion}」"
            );
            let reason = match text(row, "status") {
                "pass" => None,
                "fail" => Some("未通过"),
                "untested" => Some("未测试"),
                "blocked" => Some("受阻"),
                _ => Some("缺少有效状态"),
            };
            if let Some(reason) = reason {
                anyhow::bail!("第 {index} 项「{criterion}」{reason}，不能放行");
            }
            for (key, label) in [("actual", "实测结果"), ("evidence", "验收依据")] {
                let value = text(row, key);
                ensure!(
                    !value.trim().is_empty() && value.len() <= 2048,
                    "第 {index} 项「{criterion}」须填写{label}，不超过 2048 字节"
                );
            }
        }
        Ok(())
    }
    fn checks(&self, files: &Value) -> Result<Vec<Value>> {
        let map = files.as_object().context("交付文件清单缺失")?;
        let mut folded = BTreeSet::new();
        for name in map.keys() {
            ensure!(
                folded.insert(name.replace('\\', "/").to_lowercase()),
                "文件名存在大小写冲突"
            );
        }
        Ok(self.files.iter().map(|f|{
            let actual=map.get(&f.path.replace('/',"\\")).and_then(Value::as_str);
            let pass=if f.present{
                actual.is_some() && f.sha256.as_deref().is_none_or(|h|Some(h)==actual)
            }else{!folded.contains(&f.path.to_lowercase())};
            json!({"path":f.path,"present":f.present,"expected":f.sha256,"actual":actual,"pass":pass})
        }).collect())
    }
}
pub fn bind(c: &Connection, w: &Work) -> Result<()> {
    if let Some(r) = &w.release_rules {
        ensure!(w.writable(), "只读任务不能验收写入结果");
        c.execute(
            "INSERT INTO release_contracts(work,policy) VALUES(?,?)",
            params![w.id, r.fingerprint()],
        )?;
    }
    Ok(())
}
pub fn check_contract(c: &Connection, w: &Work) -> Result<()> {
    use rusqlite::OptionalExtension;
    let stored: Option<String> = c
        .query_row(
            "SELECT policy FROM release_contracts WHERE work=?",
            [&w.id],
            |r| r.get(0),
        )
        .optional()?;
    ensure!(
        stored == w.release_rules.as_ref().map(Rules::fingerprint),
        "原始验收条件已变化"
    );
    Ok(())
}
fn candidate(c: &Connection, w: &Work) -> Result<Value> {
    check_contract(c, w)?;
    let policy = w.release_rules.as_ref().context("此工作没有验收条件")?;
    ensure!(
        w.candidate_seq > 0 && matches!(&*w.status, "review" | "released"),
        "当前没有已封存的待验收版本"
    );
    let raw: String = c.query_row(
        "SELECT body FROM events WHERE seq=? AND work=? AND rev=? AND kind='release.staged'",
        params![w.candidate_seq, w.id, w.rev],
        |r| r.get(0),
    )?;
    let v: Value = serde_json::from_str(&raw)?;
    ensure!(
        v["policy"] == policy.fingerprint()
            && v["path"] == w.published
            && v["combined"] == !w.merge_token.is_empty()
            && (!policy.require_evidence || !w.evidence_token.is_empty()),
        "待验收版本、证据或验收条件发生变化"
    );
    Ok(v)
}
fn pin(c: &Connection, w: &Work, v: &Value) -> Result<(String, u64)> {
    let mut notes =
        c.prepare("SELECT id,rev,state,digest FROM notes WHERE work=? ORDER BY rowid")?;
    let mut rows = notes.query([&w.id])?;
    let mut h = Sha256::new();
    let mut open = 0;
    while let Some(row) = rows.next()? {
        let state = row.get::<_, String>(2)?;
        if state == "open" {
            open += 1;
        }
        h.update(serde_json::to_vec(&json!([
            row.get::<_, String>(0)?,
            row.get::<_, u64>(1)?,
            state,
            row.get::<_, String>(3)?
        ]))?);
    }
    let epoch:i64=c.query_row("SELECT coalesce(max(seq),0) FROM events WHERE work=? AND rev=? AND kind IN ('advice.received','advice.decided','release.revoked','core.report','control.receipt','control.expired','files.measured','work.error')",params![w.id,w.rev],|r|r.get(0))?;
    let token = hash(
        json!([
            "clearance/1",
            w.id,
            w.rev,
            w.candidate_seq,
            w.instance,
            w.turn,
            w.digest,
            w.merge_token,
            w.evidence_token,
            w.change_scope,
            w.decision,
            w.review_epoch,
            hash(&w.plan),
            hash(&w.goal),
            hash(&w.prompt),
            hash(&w.reply),
            hash(&w.project),
            v,
            hex(h.finalize()),
            epoch
        ])
        .to_string(),
    );
    Ok((token, open))
}
pub(crate) fn recheck_basis(c: &Connection, w: &Work, expected: &str) -> Result<()> {
    let (basis, open) = pin(c, w, &candidate(c, w)?)?;
    ensure!(open == 0 && basis == expected, "复核依据已变化");
    Ok(())
}
fn adopted(c: &Connection, w: &Work) -> Result<Vec<(String, String)>> {
    let mut st =
        c.prepare("SELECT path,digest FROM notes WHERE work=? AND state='adopt' ORDER BY rowid")?;
    Ok(st
        .query_map([&w.id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}
fn review_docs(w: &Work, docs: &[(String, String)]) -> Result<()> {
    for (name, digest) in docs {
        let path = PathBuf::from(name);
        ensure!(
            path.parent() == Some(&w.dir().join("inbox"))
                && fs::metadata(&path)?.len() <= 512 * 1024
                && hash(fs::read(&path)?) == *digest,
            "已采纳的复审原件缺失或变化"
        );
    }
    Ok(())
}
fn has_evidence(w: &Work, v: &Value) -> bool {
    !w.evidence_token.is_empty() || v.get("evidence").is_some()
}

fn verify_material(
    c: &Connection,
    w: &Work,
    v: &Value,
    docs: &[(String, String)],
) -> Result<Vec<Value>> {
    let rules = w.release_rules.as_ref().context("缺少验收条件")?;
    let matches_work = if w.merge_token.is_empty() {
        v["digest"] == w.digest
    } else {
        v["copy"] == w.digest && v["token"] == w.merge_token
    };
    ensure!(
        matches_work && v["manifest"].is_string(),
        "封存版本或清单不匹配"
    );
    review_docs(w, docs)?;
    if has_evidence(w, v) {
        ensure!(
            v["evidence"] == assurance::enforce_on(c, w)?,
            "封存证据已变化"
        );
    }
    let (verified, manifest) = workspace::merge::verify_files(&w.id, v)?;
    ensure!(
        verified["valid"] == true && manifest["revision"] == w.rev,
        "候选成果或文件清单损坏"
    );
    if w.duty == "lead" {
        ensure!(
            manifest["thread"] == w.thread && manifest["turn"] == w.turn,
            "封存清单与原施工对话不符"
        );
    }
    rules.checks(&manifest["files"])
}
pub fn review(c: &Connection, q: &Value) -> Result<Value> {
    let w = store::load(c, text(q, "id"))?;
    ensure!(
        q["rev"] == w.rev && q["seq"] == w.candidate_seq,
        "验收轮次或候选版本已经变化"
    );
    let v = candidate(c, &w)?;
    let rules = w.release_rules.as_ref().unwrap();
    let (token, open) = pin(c, &w, &v)?;
    let checks = verify_material(c, &w, &v, &adopted(c, &w)?)?;
    let ready = open == 0 && checks.iter().all(|a| a["pass"] == true) && w.status == "review";
    let mut packet = json!({"id":w.id,"rev":w.rev,"seq":w.candidate_seq,"status":w.status,"approval":w.approval_seq,
        "reviewBasis":token,"criteria":rules.criteria,"structured":rules.structured,"checks":checks,"openReviews":open,"ready":ready,
        "digest":v["digest"],"path":w.published,"combined":v["combined"],"evidenceVerified":!w.evidence_token.is_empty()});
    if w.status == "released" && rules.structured {
        ensure!(open == 0, "仍有未决意见，验收依据已变化");
        let proof = approval_proof(c, &w, &v, &token)?;
        packet["approvedChecks"] = proof["checks"].clone();
    }
    Ok(packet)
}
pub fn approve(c: &Connection, w: &mut Work, q: &Value, checked: &Value) -> Result<i64> {
    ensure!(
        w.status == "review"
            && w.approval_seq == 0
            && q["confirm"] == true
            && q["seq"] == w.candidate_seq
            && checked["ready"] == true,
        "请先核对候选版本、处理未决意见、满足全部文件要求并明确确认"
    );
    let v = candidate(c, w)?;
    let (basis, open) = pin(c, w, &v)?;
    ensure!(
        open == 0 && q["reviewBasis"] == basis && checked["reviewBasis"] == basis,
        "验收期间候选版本或意见有变化，请重新核验"
    );
    let rules = w.release_rules.as_ref().unwrap();
    let mut release = v;
    let mut proof = json!({"candidate":w.candidate_seq,"basis":basis,"op":q["op"]});
    if rules.structured {
        ensure!(
            q.get("findings").is_none(),
            "此工作要求逐项验收，请提交 checks，不能使用旧版文字结论"
        );
        rules.require_passes(&q["checks"])?;
        // Same normalization as store::apply's operation key.
        proof["op"] = json!(text(q, "op").trim());
        proof["criteria"] = json!(rules.criteria);
        proof["checks"] = q["checks"].clone();
    } else {
        rules.require_findings(&q["findings"])?;
        proof["findings"] = q["findings"].clone();
    }
    release["clearance"] = proof;
    store::record(
        c,
        w,
        if w.merge_token.is_empty() {
            "release.ready"
        } else {
            "release.combined"
        },
        release,
    )?;
    w.approval_seq = c.last_insert_rowid();
    w.status = "released".into();
    Ok(w.approval_seq)
}
pub fn revoke(c: &Connection, w: &mut Work, reason: &str) -> Result<()> {
    ensure!(
        w.release_rules.is_some() && w.status == "released" && w.approval_seq > 0,
        "当前没有可撤销的验收许可"
    );
    store::record(
        c,
        w,
        "release.revoked",
        json!({"approval":w.approval_seq,"candidate":w.candidate_seq,"reason":reason}),
    )?;
    w.status = "review".into();
    w.approval_seq = 0;
    Ok(())
}
fn approval_proof(c: &Connection, w: &Work, v: &Value, basis: &str) -> Result<Value> {
    let rules = w.release_rules.as_ref().context("缺少验收条件")?;
    let kind = if w.merge_token.is_empty() {
        "release.ready"
    } else {
        "release.combined"
    };
    let raw: String = c.query_row(
        "SELECT body FROM events WHERE seq=? AND work=? AND rev=? AND kind=?",
        params![w.approval_seq, w.id, w.rev, kind],
        |r| r.get(0),
    )?;
    let mut release: Value = serde_json::from_str(&raw)?;
    let proof = release
        .as_object_mut()
        .and_then(|m| m.remove("clearance"))
        .context("缺少验收记录")?;
    ensure!(
        &release == v && proof["basis"] == basis && proof["candidate"] == w.candidate_seq,
        "验收依据、文件或复审状态已改变"
    );
    if rules.structured {
        ensure!(
            proof["criteria"] == json!(rules.criteria),
            "原验收条件已变化"
        );
        rules.require_passes(&proof["checks"])?;
        // The approval operation and event are committed atomically. A valid
        // looking replacement row under the same event id must not be enough.
        let op = proof["op"].as_str().context("缺少验收操作号")?;
        let body: String = c
            .query_row("SELECT body FROM ops WHERE id=?", [op], |r| r.get(0))
            .context("缺少对应的验收收据")?;
        let receipt: Value = serde_json::from_str(&body)?;
        ensure!(
            receipt["cmd"] == "approve_release"
                && receipt["op"] == op
                && receipt["id"] == w.id
                && receipt["rev"] == w.rev
                && receipt["approval"] == w.approval_seq
                && receipt["checksSha256"] == hash(proof["checks"].to_string()),
            "验收结论与原操作收据不一致"
        );
    } else {
        rules.require_findings(&proof["findings"])?;
    }
    Ok(proof)
}
pub(crate) fn approved(c: &Connection, w: &Work) -> Result<(Value, Value)> {
    ensure!(
        w.status == "released" && w.approval_seq > w.candidate_seq,
        "缺少当前轮次的验收许可"
    );
    let v = candidate(c, w)?;
    let (basis, open) = pin(c, w, &v)?;
    ensure!(open == 0, "仍有未决意见，验收依据已变化");
    let proof = approval_proof(c, w, &v, &basis)?;
    Ok((v, proof))
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApprovedInput {
    pub id: String,
    pub rev: u64,
    pub digest: String,
    pub approval: i64,
}

pub(crate) struct Dependency<'db> {
    db: &'db Connection,
    pub binding: String,
    work: Work,
    candidate: Value,
    docs: Vec<(String, String)>,
    attachment: Option<mission::Attachment>,
}

impl Dependency<'_> {
    pub fn receipt(&self) -> ApprovedInput {
        ApprovedInput {
            id: self.work.id.clone(),
            rev: self.work.rev,
            // Combined deliveries have a different digest from the working copy.
            digest: text(&self.candidate, "digest").to_owned(),
            approval: self.work.approval_seq,
        }
    }

    pub fn directories(&self) -> Result<Vec<PathBuf>> {
        let mut paths = vec![PathBuf::from(&self.work.published)];
        if !self.docs.is_empty() || !self.work.evidence_token.is_empty() {
            paths.push(self.work.dir());
        }
        if let Some(attachment) = &self.attachment {
            paths.push(attachment.versions_dir()?);
        }
        Ok(paths)
    }

    // The external text and its sealed copy are separate from MANIFEST.json.
    pub fn verify_attachment(&self) -> Result<()> {
        if let Some(attachment) = &self.attachment {
            attachment.verify(&self.work)?;
        }
        Ok(())
    }

    // Only the read phase scans the project, review documents and evidence.
    pub fn verify_files(&self) -> Result<()> {
        let checks = verify_material(self.db, &self.work, &self.candidate, &self.docs)?;
        ensure!(checks.iter().all(|a| a["pass"] == true), "文件要求不满足");
        Ok(())
    }
}

// Rebuild the binding from the current DB snapshot under the claim lock,
// including paths omitted by pin(). Keep it even if the file check fails.
pub(crate) fn dependency<'db>(c: &'db Connection, id: &str, rev: u64) -> Result<Dependency<'db>> {
    let w = store::load(c, id)?;
    ensure!(w.id == id && w.rev == rev, "前置轮次已变化");
    let (v, proof) = approved(c, &w)?;
    let attachment = if !w.mission.is_empty() || !w.duty.is_empty() {
        mission::check_delivery(c, &w, &proof)?
    } else {
        None
    };
    let docs = adopted(c, &w)?;
    let evidence = has_evidence(&w, &v)
        .then(|| assurance::database_binding(c, &w, &v["evidence"]))
        .transpose()?;
    // proof includes the freshly recomputed basis, which pins the staged event.
    Ok(Dependency {
        db: c,
        binding: hash(
            json!([
                w.approval_seq,
                proof,
                docs,
                evidence,
                w.thread,
                w.mission,
                w.duty,
                attachment.as_ref().map(mission::Attachment::registration)
            ])
            .to_string(),
        ),
        work: w,
        candidate: v,
        docs,
        attachment,
    })
}
pub fn require_approval(c: &Connection, w: &Work, seq: i64, read_docs: bool) -> Result<()> {
    if w.release_rules.is_none() {
        return check_contract(c, w);
    }
    ensure!(
        w.status == "released" && w.approval_seq == seq && seq > 0 && !w.merge_token.is_empty(),
        "需要当前合并版本有效的验收许可"
    );
    approved(c, w)?;
    if read_docs {
        review_docs(w, &adopted(c, w)?)?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_policy_hash_is_stable() -> Result<()> {
        let original = json!({"criteria":["回放"],"files":[],"requireEvidence":false});
        let mut rules = Rules::parse(&json!({"releaseRules":original}))?.unwrap();
        assert!(!rules.structured);
        assert_eq!(json!(rules), original);
        assert_eq!(rules.fingerprint(), hash(original.to_string()));
        rules.structured = true;
        assert_ne!(rules.fingerprint(), hash(original.to_string()));
        Ok(())
    }
    #[test]
    fn ordered_checks_block_every_non_pass_and_incomplete_proof() -> Result<()> {
        let rules = Rules::parse(&json!({"releaseRules":{
            "criteria":["打开入口","保留格式"],"structured":true
        }}))?
        .unwrap();
        let first = json!({"status":"pass","actual":"入口已打开","evidence":"录屏 A"});
        let second =
            json!({"criterion":"保留格式","status":"pass","actual":"格式一致","evidence":"报告 B"});
        rules.require_passes(&json!([first, second]))?;
        for wrong in [
            Value::Null,
            json!([]),
            json!([first]),
            json!([second, first]),
            json!([first, second, second]),
            json!([first, {}]),
            json!([first, "pass"]),
        ] {
            assert!(rules.require_passes(&wrong).is_err());
        }
        for (key, value) in [
            ("status", json!("fail")),
            ("status", json!("untested")),
            ("status", json!("blocked")),
            ("status", json!("ok")),
            ("status", json!(true)),
            ("actual", json!("  ")),
            ("evidence", Value::Null),
            ("evidence", json!(" ")),
            ("actual", json!("天".repeat(683))),
            ("criterion", json!(null)),
            ("optional", json!(true)),
        ] {
            let mut checks = json!([first, second]);
            checks[1][key] = value;
            let reason = rules.require_passes(&checks).unwrap_err().to_string();
            assert!(reason.contains("保留格式"), "{reason}");
        }
        Ok(())
    }
    #[test]
    fn a_structured_approval_rechecks_the_same_candidate_and_receipt() -> Result<()> {
        let c = Connection::open_in_memory()?;
        c.execute_batch(
            "CREATE TABLE release_contracts(work TEXT PRIMARY KEY,policy TEXT);
             CREATE TABLE notes(id TEXT,work TEXT,rev INTEGER,state TEXT,digest TEXT,path TEXT);
             CREATE TABLE events(seq INTEGER PRIMARY KEY,work TEXT,rev INTEGER,at INTEGER,kind TEXT,body TEXT);
             CREATE TABLE ops(id TEXT PRIMARY KEY,body TEXT);",
        )?;
        let mut w = Work {
            id: "work".into(),
            status: "review".into(),
            published: "fixture".into(),
            merge_token: "combined".into(),
            rev: 2,
            release_rules: Rules::parse(&json!({"releaseRules":{
                "criteria":["进入应用"],"structured":true
            }}))?,
            ..Work::default()
        };
        bind(&c, &w)?;
        let v = json!({"policy":w.release_rules.as_ref().unwrap().fingerprint(),
            "path":w.published,"combined":true});
        store::record(&c, &w, "release.staged", v.clone())?;
        w.candidate_seq = c.last_insert_rowid();
        let (basis, _) = pin(&c, &w, &v)?;
        let checked = json!({"ready":true,"reviewBasis":basis});
        let mut q = json!({"op":" sign ", "seq":w.candidate_seq,"confirm":true,
            "reviewBasis":basis,"findings":["未通过"]});
        assert!(approve(&c, &mut w, &q, &checked).is_err());
        q.as_object_mut().unwrap().remove("findings");
        assert!(approve(&c, &mut w, &q, &checked).is_err());
        q["checks"] = json!([{"status":"fail","actual":"打不开","evidence":"录像"}]);
        assert!(approve(&c, &mut w, &q, &checked).is_err());
        assert_eq!(w.status, "review");
        assert_eq!(w.approval_seq, 0);
        q["checks"] = json!([{"status":"pass","actual":"已打开","evidence":"录像二"}]);
        let mut wrong = q.clone();
        wrong["seq"] = json!(w.candidate_seq + 1);
        assert!(approve(&c, &mut w, &wrong, &checked).is_err());
        let seq = approve(&c, &mut w, &q, &checked)?;
        assert!(require_approval(&c, &w, seq, false).is_err());
        let receipt = json!({"cmd":"approve_release","id":w.id,"rev":w.rev,"op":"sign",
            "approval":seq,"checksSha256":hash(q["checks"].to_string())});
        c.execute("INSERT INTO ops VALUES('sign',?)", [receipt.to_string()])?;
        require_approval(&c, &w, seq, true)?;
        let mut changed = v.clone();
        changed["clearance"] = approval_proof(&c, &w, &v, &basis)?;
        assert_eq!(changed["clearance"]["criteria"], json!(["进入应用"]));
        changed["clearance"]["checks"][0]["evidence"] = json!("另一份录像");
        c.execute(
            "UPDATE events SET body=? WHERE seq=?",
            params![changed.to_string(), seq],
        )?;
        assert!(require_approval(&c, &w, seq, false).is_err());
        Ok(())
    }
    #[test]
    fn rules_are_explicit_and_bounded() {
        for raw in [
            json!({}),
            json!({"criteria":[]}),
            json!({"criteria":["a"," a"]}),
            json!({"criteria":["a"],"files":[{"path":"../x","present":true}]}),
            json!({"criteria":["a"],"files":[{"path":"a","present":false,"sha256":hash("x")}]}),
            json!({"criteria":["a"],"unused":1}),
        ] {
            assert!(Rules::parse(&json!({"releaseRules":raw})).is_err());
        }
    }
    #[test]
    fn final_paths_use_case_exact_positive_and_folded_negative() -> Result<()> {
        let rules=Rules::parse(&json!({"releaseRules":{"criteria":["核对"],"files":[{"path":"src/a","present":true,"sha256":hash("ok")},{"path":"gone","present":false}]}}))?.unwrap();
        let m = json!({"src\\a":hash("ok")});
        assert!(rules.checks(&m)?.iter().all(|x| x["pass"] == true));
        assert!(
            rules
                .checks(&json!({"src\\a":hash("wrong"),"GONE":hash("ok")}))?
                .iter()
                .all(|x| x["pass"] == false)
        );
        Ok(())
    }
}
