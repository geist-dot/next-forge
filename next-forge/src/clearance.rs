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
    #[serde(default)]
    pub require_evidence: bool,
    #[serde(default)]
    pub files: Vec<FileRule>,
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
fn review_docs(c: &Connection, w: &Work) -> Result<()> {
    let mut st = c.prepare("SELECT path,digest FROM notes WHERE work=? AND state='adopt'")?;
    let mut rows = st.query([&w.id])?;
    while let Some(row) = rows.next()? {
        let path = PathBuf::from(row.get::<_, String>(0)?);
        ensure!(
            path.parent() == Some(&w.dir().join("inbox"))
                && fs::metadata(&path)?.len() <= 512 * 1024
                && hash(fs::read(&path)?) == row.get::<_, String>(1)?,
            "已采纳的复审原件缺失或变化"
        );
    }
    Ok(())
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
    let verified = workspace::merge::verify(c, q)?;
    ensure!(
        verified["valid"] == true && verified["manifestPinned"] == true,
        "候选成果或文件清单损坏"
    );
    let bytes = fs::read(PathBuf::from(&w.published).join("MANIFEST.json"))?;
    ensure!(v["manifest"] == hash(&bytes), "核对期间清单变化");
    let manifest: Value = serde_json::from_slice(&bytes)?;
    let checks = rules.checks(&manifest["files"])?;
    review_docs(c, &w)?;
    if !w.evidence_token.is_empty() {
        ensure!(v["evidence"] == assurance::enforce(&w)?, "封存证据已变化");
    }
    let ready = open == 0 && checks.iter().all(|a| a["pass"] == true) && w.status == "review";
    Ok(
        json!({"id":w.id,"rev":w.rev,"seq":w.candidate_seq,"status":w.status,"approval":w.approval_seq,
        "reviewBasis":token,"criteria":rules.criteria,"checks":checks,"openReviews":open,"ready":ready,
        "digest":v["digest"],"path":w.published,"combined":v["combined"],"evidenceVerified":!w.evidence_token.is_empty()}),
    )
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
    let answers = q["findings"].as_array().context("请逐项填写验收结果")?;
    let rules = w.release_rules.as_ref().unwrap();
    ensure!(
        answers.len() == rules.criteria.len()
            && answers.iter().all(|s| s
                .as_str()
                .is_some_and(|t| !t.trim().is_empty() && t.len() <= 2048)),
        "每个验收条件都要有对应的结论，每条不超过 2048 字节"
    );
    let mut release = v;
    release["clearance"] =
        json!({"candidate":w.candidate_seq,"basis":basis,"findings":answers,"op":q["op"]});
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
pub fn require_approval(c: &Connection, w: &Work, seq: i64, read_docs: bool) -> Result<()> {
    check_contract(c, w)?;
    if w.release_rules.is_none() {
        return Ok(());
    }
    ensure!(
        w.status == "released" && w.approval_seq == seq && seq > 0,
        "需要当前版本有效的验收许可"
    );
    let v = candidate(c, w)?;
    let (basis, open) = pin(c, w, &v)?;
    let raw: String = c.query_row(
        "SELECT body FROM events WHERE seq=? AND work=? AND rev=? AND kind='release.combined'",
        params![seq, w.id, w.rev],
        |r| r.get(0),
    )?;
    let mut release: Value = serde_json::from_str(&raw)?;
    let proof = release
        .as_object_mut()
        .and_then(|m| m.remove("clearance"))
        .context("缺少验收记录")?;
    ensure!(
        release == v
            && open == 0
            && proof["basis"] == basis
            && proof["candidate"] == w.candidate_seq,
        "验收依据、文件或复审状态已改变"
    );
    if read_docs {
        review_docs(c, w)?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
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
