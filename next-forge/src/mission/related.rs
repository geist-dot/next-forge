//! Source locations for a repair, never an extra release condition.
use super::*;
use std::{collections::BTreeMap, io::Read, path::Path};
mod references;

const MAX_FILE: usize = 256 * 1024;
const MAX_TOTAL: usize = 4 * 1024 * 1024;
const MAX_FILES: usize = 192;
const MAX_MANIFEST: usize = 4 * 1024 * 1024;

pub(super) const POINTER: &str = "请核对 reviewFeedback.relatedChecks 中列出的同版代码位置。它们只提示相同写法和可能的调用关系。对照实际输入和正常用法，判断是否受同一缺陷影响。线索不增加验收要求或修改权限。";

pub(super) fn summaries(hints: &Value) -> Vec<String> {
    let location = |v: &Value| format!("{}:{}", text(v, "file"), v["line"]);
    hints["locations"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| {
            let relation = match text(row, "kind") {
                "sameVariant" => "相同枚举项",
                "sameField" => "同名字段",
                _ => "同名函数",
            };
            let mut line = format!(
                "条件 {} · {relation}   {} → {}",
                row["check"],
                location(&row["from"]),
                location(&row["target"])
            );
            if row["caller"].is_object() {
                line.push_str(&format!("   可能的调用处 {}", location(&row["caller"])));
            }
            line
        })
        .collect()
}

// Read only the platform's own sealed manifest and paths from it. Reviewer
// prose is matched against names in memory, never converted to an open path.
fn read_pinned(path: &Path, digest: &str, limit: usize) -> Option<Vec<u8>> {
    if !path.is_absolute() || digest.len() != 64 {
        return None;
    }
    for dir in path.ancestors().skip(1) {
        if !workspace::safe_file(dir).ok()?.is_dir() {
            return None;
        }
    }
    let meta = workspace::safe_file(path).ok()?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= limit && hash(&bytes) == digest).then_some(bytes)
}

fn paths(manifest: &Value) -> Option<BTreeMap<String, &str>> {
    let mut entries = BTreeMap::new();
    for (raw, h) in manifest["files"].as_object()? {
        let Some(path) = scope::relative(raw) else {
            continue;
        };
        if !references::supported(&path)
            || path.len() > 160
            || !path
                .chars()
                .all(|c| c.is_alphanumeric() || "._-/".contains(c))
            || clean(&path) != path
        {
            continue;
        }
        if entries.insert(path, h.as_str()?).is_some() {
            return None;
        }
    }
    Some(entries)
}

// Run after the normal candidate check and before taking the writer. Absent,
// ambiguous or unreadable material never changes the repair decision.
pub(super) fn prepare(c: &Connection, m: &Mission, w: &Work, packet: &Value) -> Option<Value> {
    if m.phase != "reviewing"
        || m.supervision.is_none()
        || m.reviewer.is_empty()
        || w.status != "review"
        || w.id != m.lead
        || w.mission != m.id
        || packet["ready"] != true
        || packet["reviewBasis"] != m.basis
        || packet["id"] != w.id
        || packet["rev"] != w.rev
        || packet["seq"] != w.candidate_seq
        || packet["digest"] != w.digest
        || packet["path"] != w.published
    {
        return None;
    }
    let anchors = references::anchors(&m.verdict);
    if anchors.is_empty() {
        return None;
    }
    let pin: String = c
        .query_row(
            "SELECT json_extract(body,'$.manifest') FROM events
         WHERE seq=? AND work=? AND rev=? AND kind='release.staged'",
            params![w.candidate_seq, w.id, w.rev],
            |r| r.get(0),
        )
        .ok()?;
    let sealed = Path::new(&w.published);
    if sealed.parent()? != root().join("deliveries").join(&w.id) {
        return None;
    }
    let bytes = read_pinned(&sealed.join("MANIFEST.json"), &pin, MAX_MANIFEST)?;
    let manifest: Value = serde_json::from_slice(&bytes).ok()?;
    if manifest["id"] != w.id || manifest["revision"] != w.rev || manifest["digest"] != w.digest {
        return None;
    }
    let entries = paths(&manifest)?;
    let result = references::find(anchors, &entries, |path, limit| {
        let buf = read_pinned(&sealed.join("project").join(path), entries[path], limit)?;
        String::from_utf8(buf).ok()
    })?;
    Some(
        json!({"seq":w.candidate_seq, "reviewer":m.reviewer,"leadRev":w.rev,
        "digest":w.digest, "basis":binding(m,w), "locations":result.locations,
        "limited":result.limited}),
    )
}

fn binding(m: &Mission, w: &Work) -> String {
    hash(
        json!([
            m.id,
            w.id,
            w.rev,
            w.candidate_seq,
            w.digest,
            m.reviewer,
            m.basis,
            m.verdict
        ])
        .to_string(),
    )
}

// Advice or a budget extension may arrive long after the 100-message window.
// Select the original sealed review, never a prior candidate's similar text.
pub(super) fn attach(c: &Connection, m: &Mission, w: &Work, feedback: &mut Value) -> Result<()> {
    if m.supervision.is_none()
        || m.reviewer.is_empty()
        || feedback["source"] == "verification"
        || feedback["work"] != m.reviewer
        || feedback["seq"] != w.candidate_seq
        || feedback["checks"] != m.verdict
        || feedback["rev"] != w.rev + 1
    {
        return Ok(());
    }
    let row: Option<String> = c
        .query_row(
            "SELECT json_extract(body,'$.data') FROM mission_log WHERE mission=? AND
         CASE WHEN json_valid(body) THEN json_extract(body,'$.event')='review.related' END
         ORDER BY seq DESC LIMIT 1",
            [&m.id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(raw) = row
        && let Ok(mut hints) = serde_json::from_str::<Value>(&raw)
        && hints["seq"] == w.candidate_seq
        && hints["reviewer"] == m.reviewer
        && hints["leadRev"] == w.rev
        && hints["digest"] == w.digest
        && hints["basis"] == binding(m, w)
        && hints["locations"].as_array().is_some_and(|a| !a.is_empty())
    {
        hints.as_object_mut().unwrap().remove("basis");
        feedback["relatedChecks"] = hints;
    }
    Ok(())
}
