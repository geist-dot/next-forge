//! Three-way whole-file selection into a NEW directory. Neither source is mutated.
use super::*;
use rusqlite::{Connection, params};
use std::collections::BTreeSet;
type Choices = BTreeMap<String, String>;
pub(crate) fn choices(q: &Value) -> Result<Choices> {
    let Some(v) = q.get("resolutions") else {
        return Ok(Choices::new());
    };
    let choices: Choices = serde_json::from_value(v.clone())?;
    ensure!(
        choices
            .values()
            .all(|s| matches!(s.as_str(), "original" | "copy")),
        "冲突选择应为 original 或 copy"
    );
    Ok(choices)
}
struct Plan {
    snapshot: Snapshot,
    original: Snapshot,
    selected: BTreeSet<String>,
    report: Value,
}
fn select(
    base: &Snapshot,
    original: &Snapshot,
    copy: &Snapshot,
    choices: &Choices,
) -> Result<(Snapshot, BTreeSet<String>, Vec<Value>, usize)> {
    let mut files = Snapshot::new();
    let mut selected = BTreeSet::new();
    let mut diff = Vec::new();
    let mut conflicts = 0;
    let mut used = 0;
    let paths = base
        .keys()
        .chain(original.keys())
        .chain(copy.keys())
        .collect::<BTreeSet<_>>();
    for name in paths {
        let (b, o, f) = (base.get(name), original.get(name), copy.get(name));
        let (side, conflict) = if o == f {
            ("same", false)
        } else if o == b {
            ("copy", false)
        } else if f == b {
            ("original", false)
        } else if let Some(s) = choices.get(name) {
            used += 1;
            (s.as_str(), true)
        } else {
            conflicts += 1;
            ("conflict", true)
        };
        let chosen = if side == "copy" { f } else { o };
        if side != "conflict"
            && let Some(h) = chosen
        {
            files.insert(name.clone(), h.clone());
            if side == "copy" {
                selected.insert(name.clone());
            }
        }
        if b != o || b != f {
            diff.push(
                json!({"path":name,"base":b,"original":o,"copy":f,"side":side,"conflict":conflict}),
            );
        }
    }
    ensure!(used == choices.len(), "选择中包含已变化或不存在的冲突");
    let folded = files
        .keys()
        .map(|s| s.to_lowercase())
        .collect::<BTreeSet<_>>();
    ensure!(
        folded.len() == files.len()
            && files.keys().all(|s| Path::new(s)
                .ancestors()
                .skip(1)
                .all(|a| !folded.contains(&a.to_string_lossy().to_lowercase()))),
        "文件和目录或大小写冲突，请先整理后重新核对"
    );
    Ok((files, selected, diff, conflicts))
}
fn plan(c: &Connection, w: &Work, choices: &Choices) -> Result<Plan> {
    ensure!(
        w.mode == "copy" && !w.digest.is_empty(),
        "仅已核验的副本支持合并"
    );
    ensure!(source(&w.project)? == w.project, "原项目位置已变化");
    let base = pinned_base(c, w)?;
    let expected:String=c.query_row("SELECT json_extract(body,'$.base') FROM events WHERE work=? AND rev=? AND kind='files.measured' ORDER BY seq DESC LIMIT 1",params![w.id,w.rev],|r|r.get(0))?;
    ensure!(digest(&base) == expected, "原始清单变化");
    let original = scan(Path::new(&w.project), None)?;
    let mut copy = scan(Path::new(&w.path), None)?;
    ensure!(digest(&copy) == w.digest, "施工副本已有新变化");
    // Treat every out-of-scope path as unchanged on the worker side.
    // Preserve original additions, edits and deletions even for conflicting content.
    let mut excluded = BTreeMap::new();
    if let Some(policy) = &w.change_scope {
        let paths = base
            .keys()
            .chain(copy.keys())
            .cloned()
            .collect::<BTreeSet<_>>();
        for path in paths {
            if copy.get(&path) != base.get(&path) && !policy.permits(&path) {
                excluded.insert(path.clone(), copy.remove(&path));
                if let Some(before) = base.get(&path) {
                    copy.insert(path, before.clone());
                }
            }
        }
    }
    let (snapshot, selected, mut diff, conflicts) = select(&base, &original, &copy, choices)?;
    if w.change_scope.is_some() {
        diff.retain(|v| !excluded.contains_key(text(v, "path")));
        for (name, worker) in &excluded {
            diff.push(json!({"path":name,"base":base.get(name),"copy":worker,"original":original.get(name),"side":"original","conflict":false,"excluded":true}));
        }
        diff.sort_by(|a, b| text(a, "path").cmp(text(b, "path")));
        check_clean_scope(w, &original, &snapshot)?;
    }
    let mut report = json!({"id":w.id,"rev":w.rev,"base":expected,"original":digest(&original),"copy":w.digest,
        "resolutions":choices,"conflicts":conflicts,"changes":diff});
    if let Some(scope) = &w.change_scope {
        report["changeScope"] = json!(scope);
        report["excludedChanges"] = json!(excluded.len());
    }
    if conflicts == 0 {
        report["digest"] = json!(digest(&snapshot));
        report["token"] = json!(hash(serde_json::to_vec(&report)?));
    }
    Ok(Plan {
        snapshot,
        original,
        selected,
        report,
    })
}
pub fn compare(c: &Connection, q: &Value) -> Result<Value> {
    let w = store::load(c, text(q, "id"))?;
    ensure!(
        q["rev"] == w.rev && w.status == "done",
        "请先完成当前轮次并刷新"
    );
    let report = plan(c, &w, &choices(q)?)?.report;
    ensure!(
        q["original"].is_null() || q["original"] == report["original"],
        "原项目已变化，原冲突选择作废，请重新核对"
    );
    Ok(report)
}
pub fn publish(w: &Work) -> Result<Value> {
    let p = plan(&store::db()?, w, &w.resolutions)?;
    ensure!(
        p.report["token"] == w.merge_token,
        "尚有冲突或原项目已变化，请重新核对"
    );
    let dir = root().join("deliveries").join(&w.id);
    fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!(".pending-{}", id()));
    fs::create_dir(&tmp)?;
    let dest = dir.join(format!("r{}-combined-{}", w.rev, id()));
    let target = tmp.join("project");
    fs::create_dir(&target)?;
    let mut total = 0u64;
    for rel in p.snapshot.keys() {
        let from = if p.selected.contains(rel) {
            &w.path
        } else {
            &w.project
        };
        // rel is selected exclusively from local scans, never a caller-supplied path.
        let mut file = PathBuf::from(from);
        for part in Path::new(rel).iter() {
            file.push(part);
            safe_file(&file)?;
        }
        let out = target.join(rel);
        fs::create_dir_all(out.parent().context("路径异常")?)?;
        let mut dest = fs::File::create_new(out)?;
        total += std::io::copy(
            &mut fs::File::open(file)?.take(2_147_483_649 - total),
            &mut dest,
        )?;
        ensure!(total <= 2_147_483_648, "合并后超出副本大小上限");
    }
    ensure!(
        scan(&target, None)? == p.snapshot
            && scan(Path::new(&w.project), None)? == p.original
            && digest(&scan(Path::new(&w.path), None)?) == w.digest,
        "封存过程中内容已变化"
    );
    let h = digest(&p.snapshot);
    fs::write(
        tmp.join("MANIFEST.json"),
        serde_json::to_vec_pretty(
            &json!({"id":w.id,"revision":w.rev,"digest":h,"thread":w.thread,"turn":w.turn,"files":p.snapshot,"comparison":p.report}),
        )?,
    )?;
    fs::rename(&tmp, &dest)?;
    Ok(
        json!({"path":dest,"digest":h,"copy":w.digest,"token":w.merge_token,"original":p.report["original"],"excludedChanges":p.report["excludedChanges"],"changeScope":w.change_scope}),
    )
}
pub fn verify(c: &Connection, q: &Value) -> Result<Value> {
    let s:String=c.query_row("SELECT body FROM events WHERE work=? AND seq=? AND kind IN ('release.ready','release.combined','release.staged')",
        params![text(q,"id"),q["seq"].as_i64().context("缺少交付事件编号")?],|r|r.get(0)).context("交付不属于此工作")?;
    let v: Value = serde_json::from_str(&s)?;
    let (mut report, _) = verify_files(text(q, "id"), &v)?;
    report["seq"] = q["seq"].clone();
    Ok(report)
}

// The policy checks must use the very manifest whose bytes and file set we checked.
pub(crate) fn verify_files(id: &str, v: &Value) -> Result<(Value, Value)> {
    let p = Path::new(text(&v, "path"));
    ensure!(safe_file(p)?.is_dir(), "成果目录不可用");
    let path = p.join("MANIFEST.json");
    ensure!(safe_file(&path)?.is_file(), "交付清单不可用");
    let files = scan(&p.join("project"), None)?;
    // Check the pinned bytes at the end of the (potentially long) tree scan.
    ensure!(safe_file(&path)?.is_file(), "核对期间清单变化");
    let bytes = fs::read(path)?;
    let manifest: Value = serde_json::from_slice(&bytes)?;
    let expected = manifest["files"].as_object().context("交付文件清单缺失")?;
    let actual = digest(&files);
    let valid = files.len() == expected.len()
        && files
            .iter()
            .all(|(name, h)| expected.get(name).and_then(Value::as_str) == Some(h.as_str()))
        && actual == v["digest"]
        && manifest["digest"] == v["digest"]
        && manifest["id"] == id
        && (v["manifest"].is_null() || hash(bytes) == v["manifest"]);
    Ok((
        json!({"valid":valid,"expected":v["digest"],"actual":actual,"manifestPinned":v["manifest"].is_string()}),
        manifest,
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserve_deletes_and_require_choices_on_conflict() -> Result<()> {
        let map = |a: Vec<(&str, &str)>| a.into_iter().map(|(s, h)| (s.into(), h.into())).collect();
        let b = map(vec![("a", "1"), ("b", "2"), ("c", "3")]);
        let o = map(vec![("a", "new"), ("c", "3"), ("u", "user")]);
        let f = map(vec![("b", "2"), ("c", "output")]);
        let (_, _, _, n) = select(&b, &o, &f, &Choices::new())?;
        assert_eq!(n, 1);
        let (r, _, _, n) = select(&b, &o, &f, &map(vec![("a", "copy")]))?;
        assert_eq!(n, 0);
        assert_eq!(r, map(vec![("c", "output"), ("u", "user")]));
        assert!(select(&b, &o, &f, &map(vec![("../outside", "copy")])).is_err());
        Ok(())
    }
}
