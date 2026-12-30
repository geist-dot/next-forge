use crate::store::Work;
use crate::*;
use anyhow::{Context, bail};
use rusqlite::OptionalExtension;
use std::{collections::BTreeMap, io::Read, os::windows::fs::MetadataExt, path::Path};
pub(crate) mod deploy;
pub(crate) mod merge;
pub(crate) mod preview;
type Snapshot = BTreeMap<String, String>;

pub fn source(p: &str) -> Result<String> {
    let p = Path::new(p);
    ensure!(p.is_absolute() && p.is_dir(), "请选择本地绝对项目目录");
    let abs = p.canonicalize()?;
    let data = root().canonicalize()?;
    ensure!(
        abs.parent().is_some() && !abs.starts_with(&data) && !data.starts_with(&abs),
        "不要选择磁盘根目录、平台数据目录或其上级"
    );
    let s = abs.display().to_string();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    ensure!(s.as_bytes().get(1) == Some(&b':'), "只支持本机磁盘目录");
    Ok(s.to_string())
}
pub(crate) fn safe_file(p: &Path) -> Result<fs::Metadata> {
    let m = p.symlink_metadata()?;
    ensure!(
        m.file_attributes() & 0x400 == 0,
        "不支持链接或目录联接 {}",
        p.display()
    );
    Ok(m)
}
pub(crate) fn ignored(name: &str) -> bool {
    let k = name.to_ascii_lowercase();
    matches!(
        k.as_str(),
        ".git"
            | ".svn"
            | ".hg"
            | ".ssh"
            | ".aws"
            | ".codex"
            | "node_modules"
            | "target"
            | ".venv"
            | "__pycache__"
            | ".npmrc"
            | ".pypirc"
            | "auth.json"
            | "credentials.json"
    ) || k.starts_with(".env")
        || k.ends_with(".pem")
        || k.ends_with(".key")
}
fn scan(path: &Path, to: Option<&Path>) -> Result<Snapshot> {
    ensure!(safe_file(path)?.is_dir(), "目录不可用");
    let mut todo = vec![path.to_path_buf()];
    let mut files = Snapshot::new();
    let mut bytes = 0u64;
    if let Some(d) = to {
        fs::create_dir(d)?;
    }
    let mut count = 0;
    while let Some(dir) = todo.pop() {
        for entry in fs::read_dir(dir)? {
            let p = entry?.path();
            let name = p
                .file_name()
                .unwrap()
                .to_str()
                .context("项目中存在非 Unicode 路径")?;
            if ignored(name) {
                continue;
            }
            count += 1;
            ensure!(count <= 100_000, "文件过多，请选择较小项目");
            let m = safe_file(&p)?;
            let rel = p.strip_prefix(path)?;
            if m.is_dir() {
                if let Some(d) = to {
                    fs::create_dir(d.join(rel))?;
                }
                todo.push(p.clone());
                continue;
            }
            bytes = bytes.checked_add(m.len()).context("文件过大")?;
            ensure!(
                m.is_file() && bytes <= 2_147_483_648,
                "副本上限 2 GiB，请缩小目录"
            );
            let mut f = fs::File::open(&p)?;
            let mut h = Sha256::new();
            let mut out = to.map(|d| fs::File::create_new(d.join(rel))).transpose()?;
            let mut buf = [0; 65536];
            loop {
                let n = f.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                h.update(&buf[..n]);
                if let Some(ref mut o) = out {
                    use std::io::Write;
                    o.write_all(&buf[..n])?;
                }
            }
            files.insert(rel.display().to_string(), hex(h.finalize()));
        }
    }
    Ok(files)
}
pub fn prepare(w: &Work) -> Result<()> {
    let target = Path::new(&w.path);
    fs::create_dir_all(w.dir())?;
    if w.duty == "builder"
        && w.mode == "read"
        && w.profile.starts_with("[NEXT-FORGE:team:")
        && target == w.dir().join(format!("snapshot-{}", w.rev))
    {
        let db = store::db()?;
        let lead = store::load(&db, &w.parent)?;
        ensure!(
            lead.mission == w.mission
                && lead.duty == "lead"
                && lead.mode == "copy"
                && Path::new(&lead.path) == lead.dir().join("project"),
            "当前施工副本不可用"
        );
        // New directory per turn. Re-check the original auditor's *new* view,
        // never reuse the source tree or the pre-correction view.
        let files = scan(Path::new(&lead.path), Some(target))?;
        let d = digest(&files);
        ensure!(scan(target, None)? == files, "审计快照不完整");
        store::record(
            &db,
            w,
            "team.snapshot",
            json!({"digest":d,"leadRev":lead.rev,
            "instance":w.instance,"files":files.len()}),
        )?;
        if w.rev > 1 {
            mission::verification::prepare_entry(&db, w, &lead, &d, &files)?;
            ensure!(scan(target, None)? == files, "复查期间审计快照发生变化");
        }
        return Ok(());
    }
    if matches!(
        w.duty.as_str(),
        "consult" | "inspector" | "controller" | "builder"
    ) && w.mode == "lab"
    {
        fs::create_dir_all(target)?;
        fs::write(target.join("BRIEF.md"), "目标：从桌面随时演示精彩对局。\n")?;
        return Ok(());
    }
    if w.duty == "review" {
        // The reviewer runs on a fresh read-only copy of the exact sealed project.
        let parent = store::load(&store::db()?, &w.parent)?;
        ensure!(
            parent.mission == w.mission
                && parent.status == "review"
                && !parent.published.is_empty(),
            "复核候选已不可用"
        );
        mission::verification::prepare_review(w, &parent)?;
        let snapshot = scan(
            &PathBuf::from(&parent.published).join("project"),
            Some(target),
        )?;
        ensure!(
            digest(&snapshot) == parent.digest && scan(target, None)? == snapshot,
            "复核副本与候选不一致"
        );
        return Ok(());
    }
    if !w.writable() {
        ensure!(source(&w.path)? == w.path, "项目路径已改变");
        return Ok(());
    }
    let base = w.dir().join("base.json");
    // Every continuation can sit in the queue across pauses and restarts.
    // Check the scan we are about to save, before the driver sees the prompt.
    let expected = mission::start_digest(w)?;
    if expected.is_some() {
        ensure!(
            base.is_file() && target == w.dir().join("project"),
            "接续所需的施工副本或基线缺失"
        );
    }
    if base.is_file() {
        if w.change_scope.is_some() || w.duty == "lead" {
            pinned_base(&store::db()?, w)?;
        }
        ensure!(safe_file(target)?.is_dir(), "副本不存在");
        let state = scan(target, None)?;
        if let Some(expected) = expected {
            ensure!(
                digest(&state) == expected,
                "排队期间施工副本已变化，请核查后再接续"
            );
        }
        fs::write(
            w.dir().join(format!("start-{}.json", w.rev)),
            serde_json::to_vec(&state)?,
        )?;
        return Ok(());
    }
    ensure!(!target.exists(), "副本创建中断，拒绝重用半成品，请新建工作");
    if w.change_scope.is_some() || w.duty == "lead" {
        ensure_unbound(&store::db()?, w)?;
    }
    let state = match w.mode.as_str() {
        "lab" if w.duty == "lead" && Path::new(&w.project).is_absolute() => {
            ensure!(source(&w.project)? == w.project, "演练种子已改变");
            let snap = scan(Path::new(&w.project), Some(target))?;
            ensure!(snap == scan(target, None)?, "演练种子复制不一致");
            snap
        }
        "lab" => {
            fs::create_dir(target)?;
            fs::write(target.join("BRIEF.md"), "目标：从桌面随时演示精彩对局。\n")?;
            scan(target, None)?
        }
        "copy" => {
            ensure!(source(&w.project)? == w.project, "项目已改变");
            let snap = scan(Path::new(&w.project), Some(target))?;
            ensure!(snap == scan(target, None)?, "文件拷贝不一致");
            snap
        }
        _ => bail!("未知执行模式"),
    };
    let bytes = serde_json::to_vec(&state)?;
    fs::write(w.dir().join(format!("start-{}.json", w.rev)), &bytes)?;
    fs::write(base, bytes)?;
    if let Some(scope) = &w.change_scope {
        store::record(
            &store::db()?,
            w,
            "scope.bound",
            json!({"base":digest(&state),"policy":scope.fingerprint()}),
        )?;
    } else if w.duty == "lead" {
        // Pin the original even if the first model turn cannot be measured.
        store::record(
            &store::db()?,
            w,
            "copy.bound",
            json!({"base":digest(&state)}),
        )?;
    }
    Ok(())
}
fn digest(s: &Snapshot) -> String {
    hash(serde_json::to_vec(s).unwrap())
}
// A failed scan is positive evidence of missing verification. A later
// successful recovery scan alone cannot attest to the original contents.
pub(crate) fn unchecked_failure(c: &rusqlite::Connection, w: &Work) -> Result<Option<i64>> {
    Ok(c.query_row(
        "SELECT f.seq FROM (SELECT seq FROM events
            WHERE work=?1 AND rev=?2 AND kind='files.unavailable' ORDER BY seq DESC LIMIT 1) f
         WHERE NOT EXISTS (SELECT 1 FROM events
            WHERE work=?1 AND rev=?2 AND kind='files.checked' AND seq>f.seq
              AND json_extract(body,'$.failure')=f.seq)",
        rusqlite::params![w.id, w.rev],
        |r| r.get(0),
    )
    .optional()?)
}

// Scan without replacing any measurement, diff, or start-of-turn file.
pub(crate) fn inspect_copy(c: &rusqlite::Connection, w: &Work) -> Result<Value> {
    ensure!(
        matches!(w.mode.as_str(), "copy" | "lab") && Path::new(&w.path) == w.dir().join("project"),
        "原施工副本路径不匹配"
    );
    let base = pinned_base(c, w).context("原施工副本基线不可用")?;
    let copy = scan(Path::new(&w.path), None).context("原施工副本不可用")?;
    let current = digest(&copy);
    let input = mission::unstarted_input(c, w)?;
    if let Some(expected) = &input {
        ensure!(
            current == *expected,
            "施工副本与开工前的成果不符，请恢复原成果后再退修"
        );
    }
    // Keep the observation and all file checks. For a confirmed non-start
    // only the pinned input can establish continuity, not a later scan.
    let conflict: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM events WHERE work=? AND rev=?
         AND (kind='files.checked' OR (kind='files.measured' AND ?))
         AND json_extract(body,'$.digest') IS NOT ?)",
        rusqlite::params![w.id, w.rev, input.is_none(), current],
        |r| r.get(0),
    )?;
    ensure!(
        !conflict && (input.is_some() || w.digest.is_empty() || current == w.digest),
        "施工副本与上次计量内容不符，请核查"
    );
    Ok(json!({"digest":current,"base":digest(&base),"files":copy.len()}))
}

pub(crate) fn resume_proof(c: &rusqlite::Connection, w: &Work) -> Result<Value> {
    ensure!(
        unchecked_failure(c, w)?.is_none(),
        "本轮文件计量失败，请先在本机核查副本"
    );
    inspect_copy(c, w)
}
// Some old copies have neither a creation event nor a measurement.
// Carry the first checked baseline across the transaction and follow.
pub(crate) fn pin_resume_base(c: &rusqlite::Connection, w: &Work, proof: &Value) -> Result<()> {
    if w.change_scope.is_none() && first_binding(c, w)?.is_none() {
        let base = proof["base"].as_str().context("缺少副本基线")?;
        store::record(c, w, "copy.bound", json!({"base":base,"onResume":true}))?;
    }
    Ok(())
}
// The first claim may have failed before a copy existed. The binding is
// written on the first successful creation, which may be a later revision.
// Never search past that event for a manifest or policy that happens to match.
fn first_binding(c: &rusqlite::Connection, w: &Work) -> Result<Option<(u64, String)>> {
    Ok(c.query_row(
        "SELECT rev,body FROM events WHERE work=? AND kind IN ('scope.bound','copy.bound') ORDER BY seq LIMIT 1",
        [&w.id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()?)
}

// If dispatch failed on the first actual creation, the base itself was
// the input. Never use a later verification or an older round's initial
// manifest to discard work performed in between.
pub(crate) fn initial_input(c: &rusqlite::Connection, w: &Work) -> Result<Option<String>> {
    if let Some((rev, body)) = first_binding(c, w)?
        && rev == w.rev
    {
        let binding: Value = serde_json::from_str(&body)?;
        if binding["onResume"] != true {
            return Ok(Some(
                binding["base"]
                    .as_str()
                    .context("缺少首次施工副本摘要")?
                    .to_owned(),
            ));
        }
    }
    Ok(None)
}

pub(crate) fn ensure_unbound(c: &rusqlite::Connection, w: &Work) -> Result<()> {
    ensure!(
        first_binding(c, w)?.is_none() && !c.query_row(
            "SELECT EXISTS(SELECT 1 FROM events WHERE work=? AND kind IN ('files.measured','files.unavailable','files.checked'))",
            [&w.id], |r| r.get::<_, bool>(0))?,
        "原施工副本已绑定，不能重新创建基线"
    );
    Ok(())
}

fn pinned_base(c: &rusqlite::Connection, w: &Work) -> Result<Snapshot> {
    let base: Snapshot = serde_json::from_slice(&fs::read(w.dir().join("base.json"))?)?;
    if w.change_scope.is_none() && w.duty != "lead" {
        return Ok(base);
    }
    let fingerprint = digest(&base);
    if let Some((rev, bound)) = first_binding(c, w)? {
        ensure!((1..=w.rev).contains(&rev), "首次绑定轮次与当前工作不符");
        let proof: Value = serde_json::from_str(&bound)?;
        ensure!(
            proof["policy"] == json!(w.change_scope.as_ref().map(|s| s.fingerprint()))
                && proof["base"] == fingerprint,
            "可改范围或首次副本清单已改变"
        );
    } else {
        ensure!(w.change_scope.is_none(), "缺少首次范围绑定");
    }
    // Old unrestricted copies have no binding event. follow clears the
    // Work digest, but all recorded rounds still share one original base.
    if w.duty == "lead" && w.change_scope.is_none() {
        let conflict: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM events WHERE work=? AND kind IN ('files.measured','files.checked')
             AND json_extract(body,'$.base') IS NOT ?)",
            rusqlite::params![w.id, fingerprint], |r| r.get(0))?;
        ensure!(!conflict, "原始副本清单与计量记录不符");
    }
    Ok(base)
}
fn check_clean_scope(w: &Work, base: &Snapshot, copy: &Snapshot) -> Result<()> {
    for name in base.keys().chain(copy.keys()) {
        ensure!(
            base.get(name) == copy.get(name) || scope::permits(w, name),
            "副本含超范围改动，不能直接封存，请先核对合并或恢复副本"
        );
    }
    Ok(())
}
pub fn measure(w: &Work) -> Result<Value> {
    let conn = store::db()?;
    let base = pinned_base(&conn, w)?;
    let actual = scan(Path::new(&w.path), None)?;
    let prior = w.dir().join(format!("start-{}.json", w.rev));
    let start: Option<Snapshot> = if prior.exists() {
        Some(serde_json::from_slice(&fs::read(prior)?)?)
    } else {
        None
    };
    let prior = start.as_ref().unwrap_or(&base);
    // Only persist paths that were already in the measured project and referenced
    // by this turn's patch engine. Never read a source-supplied path from disk.
    let mut q=conn.prepare("SELECT json_extract(body,'$.target') FROM events WHERE work=? AND rev=? AND kind='core.patch_effect'")?;
    let wanted = q
        .query_map(rusqlite::params![w.id, w.rev], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<std::collections::HashSet<_>>>()?;
    let mut observed = BTreeMap::new();
    let mut round = vec![];
    let mut unattributed = 0;
    for path in actual
        .keys()
        .chain(prior.keys().filter(|k| !actual.contains_key(*k)))
    {
        let before = prior.get(path);
        let after = actual.get(path);
        let target = forge_observer::path_key(&Path::new(&w.path).join(path));
        let patched = wanted.contains(&target);
        if patched {
            observed.insert(target, json!({"path":path,"digest":after,"before":before}));
        }
        if start.is_some() && before != after {
            if !patched {
                unattributed += 1;
            }
            round.push(
                json!({"path":path,"before":before,"after":after,"patchObserved":patched,
                "action":if before.is_none(){"新增"}else if after.is_none(){"删除"}else{"修改"}}),
            );
        }
    }
    if w.change_scope.is_some() {
        for item in &mut round {
            item["inScope"] = json!(scope::permits(w, text(item, "path")));
        }
    }
    let mut round_summary = Value::Null;
    if let Some(initial) = start.as_ref() {
        let bytes = serde_json::to_vec_pretty(&round)?;
        fs::write(w.dir().join(format!("round-{}.json", w.rev)), &bytes)?;
        round_summary = json!({"start":digest(initial),"manifest":hash(&bytes),"changed":round.len(),"withoutPatch":unattributed});
    }
    let mut diff = vec![];
    for (p, before) in &base {
        let after = actual.get(p);
        if after != Some(before) {
            diff.push(json!({"path":p,"action":if after.is_some(){"修改"}else{"删除"},"before":before,"after":after}));
        }
    }
    for (p, after) in &actual {
        if !base.contains_key(p) {
            diff.push(json!({"path":p,"action":"新增","after":after}));
        }
    }
    let mut excluded = 0usize;
    if w.change_scope.is_some() {
        for item in &mut diff {
            item["inScope"] = json!(scope::permits(w, text(item, "path")));
        }
        excluded = diff.iter().filter(|v| v["inScope"] == false).count();
    }
    let changes = serde_json::to_vec_pretty(&diff)?;
    fs::write(w.dir().join(format!("changes-{}.json", w.rev)), &changes)?;
    Ok(
        json!({"digest":digest(&actual),"files":actual.len(),"changed":diff.len(),"outsideScope":excluded,"changesManifest":hash(&changes),"base":digest(&base),"observed":observed,"round":round_summary}),
    )
}
pub fn publish(w: &Work) -> Result<String> {
    let dir = root().join("deliveries").join(&w.id);
    fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!(".pending-{}", id()));
    let dest = dir.join(format!("r{}-{}-{}", w.rev, &w.digest[..12], &id()[..6]));
    let project = Path::new(&w.path);
    let source = scan(project, None)?;
    ensure!(
        digest(&source) == w.digest,
        "原副本已经变化，拒绝使用旧验收"
    );
    if w.change_scope.is_some() {
        check_clean_scope(w, &pinned_base(&store::db()?, w)?, &source)?;
    }
    fs::create_dir(&tmp)?;
    let target = tmp.join("project");
    ensure!(
        scan(project, Some(&target))? == source && scan(&target, None)? == source,
        "封存过程中发生变化"
    );
    fs::write(
        tmp.join("MANIFEST.json"),
        serde_json::to_vec_pretty(
            &json!({"id":w.id,"revision":w.rev,"digest":w.digest,"thread":w.thread,"turn":w.turn,"files":source,"changeScope":w.change_scope}),
        )?,
    )?;
    fs::rename(tmp, &dest)?;
    Ok(dest.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copy_isolated_and_filtered() -> Result<()> {
        let tmp = env::temp_dir().join(format!("forge-copy-{}", id()));
        fs::create_dir(&tmp)?;
        let original = tmp.join("source");
        fs::create_dir(&original)?;
        fs::write(original.join("未提交.txt"), "修改前")?;
        fs::write(original.join(".env.local"), "excluded")?;
        let copy = tmp.join("copy");
        let before = scan(&original, Some(&copy))?;
        assert_eq!(before.len(), 1);
        assert!(!copy.join(".env.local").exists());
        fs::write(copy.join("未提交.txt"), "副本修改")?;
        assert_ne!(digest(&before), digest(&scan(&copy, None)?));
        assert_eq!(fs::read_to_string(original.join("未提交.txt"))?, "修改前");
        fs::remove_file(copy.join("未提交.txt"))?;
        fs::remove_file(original.join("未提交.txt"))?;
        fs::remove_file(original.join(".env.local"))?;
        fs::remove_dir(original)?;
        fs::remove_dir(copy)?;
        fs::remove_dir(tmp)?;
        Ok(())
    }
}
