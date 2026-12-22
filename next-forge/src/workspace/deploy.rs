//! Opt-in, reversible application of a verified combined release. Only filtered,
//! ordinary files are changed. No force overwrite, no recursive project deletes.
use super::*;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
};
use windows_sys::Win32::{
    Foundation::GENERIC_READ,
    Storage::FileSystem::{
        DELETE, FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TEMPORARY,
        FILE_BASIC_INFO, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        FileBasicInfo, FileDispositionInfo, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        SetFileInformationByHandle,
    },
};

const MAX_BYTES: u64 = 2_147_483_648;

#[derive(Serialize, Deserialize, Clone)]
struct Change {
    path: String,
    before: Option<String>,
    after: Option<String>,
}
#[derive(Serialize, Deserialize, Clone)]
struct Entry {
    work: String,
    rev: u64,
    seq: i64,
    project: String,
    release: String,
    before: String,
    after: String,
    changes: Vec<Change>,
    // New writes mark the file at create_new, including the zero-byte window.
    #[serde(default)]
    tagged: bool,
}
fn current(c: &Connection, q: &Value) -> Result<Work> {
    let w = store::load(c, text(q, "id"))?;
    ensure!(
        w.mode == "copy"
            && w.rev == q["rev"]
            && matches!(
                w.status.as_str(),
                "released" | "review" | "done" | "stopped" | "failed"
            ),
        "仅已停止的副本可操作原项目，请刷新轮次"
    );
    ensure!(source(&w.project)? == w.project, "原项目位置已改变");
    Ok(w)
}
fn check_path(s: &str) -> Result<()> {
    use std::path::Component;
    ensure!(
        !s.is_empty()
            && Path::new(s).components().all(|p| match p {
                Component::Normal(n) => n.to_str().is_some_and(|v| {
                    !ignored(v) && !v.contains([':', '\0']) && !v.ends_with(['.', ' '])
                }),
                _ => false,
            }),
        "文件路径不在允许范围"
    );
    Ok(())
}
fn entry(c: &Connection, q: &Value, w: &Work) -> Result<(Entry, String)> {
    let project = Path::new(&w.project);
    match text(q, "mode") {
        "apply" => {
            ensure!(w.status == "released", "需要当前轮的合并成果");
            let seq = q["seq"].as_i64().context("缺少合并交付编号")?;
            clearance::require_approval(c, w, seq, true)?;
            let row:String=c.query_row("SELECT body FROM events WHERE work=? AND rev=? AND kind='release.combined' AND seq=?",params![w.id,w.rev,seq],|r|r.get(0)).context("请先核对原项目并另存合并成果")?;
            let r: Value = serde_json::from_str(&row)?;
            if r.get("evidence").is_some() || !w.evidence_token.is_empty() {
                ensure!(
                    r["evidence"] == crate::assurance::enforce(w)?,
                    "交付证据与封存记录不符"
                );
            }
            ensure!(
                r["path"] == w.published && r["token"] == w.merge_token,
                "合并版本已变化"
            );
            ensure!(
                merge::verify(c, q)?["valid"] == true,
                "交付文件或清单已变化"
            );
            if w.change_scope.is_some() || !r["changeScope"].is_null() {
                ensure!(
                    r["changeScope"] == json!(w.change_scope),
                    "交付范围已经变化"
                );
                pinned_base(c, w)?;
            }
            let original = scan(project, None)?;
            let target = scan(&Path::new(&w.published).join("project"), None)?;
            let before = digest(&original);
            let after = digest(&target);
            ensure!(
                before == r["original"] && after == r["digest"],
                "原项目或交付文件已有变化，请重新核对"
            );
            ensure!(before != after, "原项目与交付内容相同");
            let mut changes = vec![];
            for name in original
                .keys()
                .chain(target.keys())
                .collect::<BTreeSet<_>>()
            {
                if original.get(name) == target.get(name) {
                    continue;
                }
                ensure!(scope::permits(w, name), "写回内容超出可改范围");
                check_path(name)?;
                let parent = Path::new(name).parent().context("无法识别上级目录")?;
                ensure!(
                    parent
                        .ancestors()
                        .all(|s| !original.contains_key(&s.to_string_lossy().to_string())
                            && !target.contains_key(&s.to_string_lossy().to_string())),
                    "路径有文件和目录互换，拒绝原位替换"
                );
                changes.push(Change {
                    path: name.clone(),
                    before: original.get(name).cloned(),
                    after: target.get(name).cloned(),
                });
            }
            Ok((
                Entry {
                    work: w.id.clone(),
                    rev: w.rev,
                    seq,
                    project: w.project.clone(),
                    release: w.published.clone(),
                    before,
                    after,
                    changes,
                    tagged: true,
                },
                String::new(),
            ))
        }
        "rollback" | "recover" => {
            let key = text(q, "deployment");
            ensure!(
                key.len() == 32 && key.bytes().all(|v| v.is_ascii_hexdigit()),
                "缺少生效编号"
            );
            let (raw, state): (String, String) = c.query_row(
                "SELECT entry,status FROM deployments WHERE id=? AND work=?",
                params![key, w.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let e: Entry = serde_json::from_str(&raw)?;
            ensure!(e.work == w.id && e.project == w.project, "生效项目不一致");
            if q["mode"] == "rollback" {
                ensure!(state == "applied", "此记录不能撤回");
                ensure!(
                    digest(&scan(project, None)?) == e.after,
                    "生效后原项目已有新修改，拒绝覆盖"
                );
            } else {
                ensure!(
                    matches!(state.as_str(), "executing" | "interrupted"),
                    "该记录不需要恢复"
                );
            }
            check_manifest(&e, scan(&backup(w, key), None)?)?;
            Ok((e, key.to_owned()))
        }
        _ => bail!("请选择 apply、rollback 或 recover"),
    }
}
fn backup(w: &Work, key: &str) -> PathBuf {
    w.dir().join("backups").join(key)
}
fn check_manifest(e: &Entry, mut files: Snapshot) -> Result<()> {
    ensure!(digest(&files) == e.before, "备份不完整");
    let mut seen = BTreeSet::new();
    for ch in &e.changes {
        check_path(&ch.path)?;
        ensure!(
            seen.insert(&ch.path) && ch.before != ch.after && files.remove(&ch.path) == ch.before,
            "生效清单与备份不一致"
        );
        if let Some(h) = &ch.after {
            files.insert(ch.path.clone(), h.clone());
        }
    }
    ensure!(digest(&files) == e.after, "生效清单与交付摘要不一致");
    Ok(())
}
fn open_input(path: &Path) -> Result<fs::File> {
    Ok(fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?)
}
fn check_file(f: &fs::File) -> Result<u64> {
    let m = f.metadata()?;
    ensure!(
        m.is_file()
            && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && m.len() <= MAX_BYTES,
        "文件类型或大小改变"
    );
    Ok(m.len())
}
// Hash the whole pinned input and optionally prove a strict prefix in the same pass.
fn file_hash(mut f: &fs::File, prefix: Option<(u64, &str)>) -> Result<String> {
    let len = check_file(f)?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 65536];
    let mut feed = |mut remaining: u64, h: &mut Sha256| -> Result<()> {
        while remaining > 0 {
            let n = remaining.min(buf.len() as u64) as usize;
            f.read_exact(&mut buf[..n])?;
            h.update(&buf[..n]);
            remaining -= n as u64;
        }
        Ok(())
    };
    let mut remaining = len;
    if let Some((n, sha)) = prefix {
        ensure!(n < len, "暂存长度不符合中断写入");
        feed(n, &mut h)?;
        ensure!(hex(h.clone().finalize()) == sha, "暂存内容不是预期文件前缀");
        remaining -= n;
    }
    feed(remaining, &mut h)?;
    ensure!(f.read(&mut buf[..1])? == 0, "文件长度发生变化");
    Ok(hex(h.finalize()))
}
fn fingerprint(path: &Path) -> Result<Option<String>> {
    match safe_file(path) {
        Ok(_) => Ok(Some(file_hash(&open_input(path)?, None)?)),
        Err(e)
            if e.downcast_ref::<std::io::Error>()
                .is_some_and(|v| v.kind() == std::io::ErrorKind::NotFound) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}
pub(super) fn checked_target(base: &Path, name: &str, create: bool) -> Result<PathBuf> {
    check_path(name)?;
    ensure!(safe_file(base)?.is_dir(), "根目录已变化");
    let mut dir = base.to_path_buf();
    for part in Path::new(name).parent().context("缺少父目录")?.iter() {
        dir.push(part);
        if create && !dir.try_exists()? {
            fs::create_dir(&dir)?;
        }
        if dir.try_exists()? {
            ensure!(safe_file(&dir)?.is_dir(), "路径含非普通目录");
        }
    }
    Ok(base.join(name))
}
fn mv(from: &Path, to: &Path) -> Result<()> {
    fn wide(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().chain([0]).collect()
    }
    // Deliberately omit MOVEFILE_REPLACE_EXISTING. A newly occupied name wins.
    if unsafe {
        MoveFileExW(
            wide(from).as_ptr(),
            wide(to).as_ptr(),
            MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}
fn temp(path: &Path, key: &str, i: usize, kind: &str) -> PathBuf {
    path.with_file_name(format!(".forge-{key}-{i}-{kind}"))
}
fn create_stage(path: &Path) -> Result<fs::File> {
    Ok(fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .share_mode(0)
        .attributes(FILE_ATTRIBUTE_TEMPORARY)
        .open(path)?)
}
fn stage(src: &Path, name: &str, new: &Path) -> Result<()> {
    let input = open_input(&checked_target(src, name, false)?)?;
    let len = check_file(&input)?;
    let mut input = input.take(len + 1);
    let mut output = create_stage(new)?;
    #[cfg(test)]
    {
        crate::faults::point("stage_created");
        if len > 1 {
            std::io::copy(&mut (&mut input).take(1), &mut output)?;
            crate::faults::point("stage_partial");
        }
    }
    std::io::copy(&mut input, &mut output)?;
    ensure!(output.metadata()?.len() == len, "待安装文件长度发生变化");
    output.sync_all()?;
    // Clear the temporary attribute on our exclusive handle before placement.
    let mut info = FILE_BASIC_INFO {
        CreationTime: 0,
        LastAccessTime: 0,
        LastWriteTime: 0,
        ChangeTime: 0,
        FileAttributes: FILE_ATTRIBUTE_ARCHIVE,
    };
    if unsafe {
        SetFileInformationByHandle(
            output.as_raw_handle(),
            FileBasicInfo,
            (&raw mut info).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}
// Keep the name and contents locked between the final check and deletion.
fn remove_verified(path: &Path, expected: &str, require_tag: bool) -> Result<()> {
    let file = fs::OpenOptions::new()
        .access_mode(GENERIC_READ | DELETE)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    ensure!(
        (!require_tag || file.metadata()?.file_attributes() & FILE_ATTRIBUTE_TEMPORARY != 0)
            && file_hash(&file, None)? == expected,
        "待清理暂存文件发生变化，已保留"
    );
    let mut info = FILE_DISPOSITION_INFO { DeleteFile: true };
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&raw mut info).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

// A transition may temporarily contain files from BOTH bounded snapshots.
// This read-only walk never changes the limits for backups, releases or final scans.
fn recovery_snapshot(base: &Path) -> Result<Snapshot> {
    ensure!(safe_file(base)?.is_dir(), "目录不可用");
    let mut files = Snapshot::new();
    let mut todo = vec![base.to_path_buf()];
    let mut count = 0;
    let mut bytes = 0;
    while let Some(dir) = todo.pop() {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .context("项目中存在非 Unicode 路径")?;
            if ignored(name) {
                continue;
            }
            count += 1;
            ensure!(count <= 200_000, "恢复现场文件过多");
            let m = safe_file(&path)?;
            if m.is_dir() {
                todo.push(path);
                continue;
            }
            ensure!(m.is_file() && m.len() <= MAX_BYTES, "文件类型或大小改变");
            bytes += m.len();
            ensure!(bytes <= 2 * MAX_BYTES, "恢复现场过大");
            files.insert(
                path.strip_prefix(base)?.display().to_string(),
                file_hash(&open_input(&path)?, None)?,
            );
        }
    }
    Ok(files)
}
struct Residue {
    index: usize,
    dest: Option<String>,
    old: Option<String>,
    new: Option<String>,
    require_tag: bool,
}
struct Recovery {
    observed: String,
    pending: Vec<Change>,
    residues: Vec<Residue>,
    rewrite: Vec<bool>,
}
fn validate_recovery(base: &Path, backup: &Path, key: &str, e: &Entry) -> Result<Recovery> {
    let mut files = recovery_snapshot(base)?;
    let observed = digest(&files);
    let mut pending = Vec::new();
    let mut residues = Vec::new();
    let mut rewrite = Vec::with_capacity(e.changes.len());
    for (i, ch) in e.changes.iter().enumerate() {
        check_path(&ch.path)?;
        let mut take = |kind| {
            let path = temp(Path::new(&ch.path), key, i, kind)
                .display()
                .to_string();
            let value = files.remove(&path);
            if value.is_some() {
                pending.push(Change {
                    path,
                    before: None,
                    after: value.clone(),
                });
            }
            value
        };
        let new = take("new");
        let old = take("old");
        let value = files.remove(&ch.path);
        // This writer clears the previous slot before starting another one.
        // Older recoveries could themselves stop before reaching a later slot.
        ensure!(
            !e.tagged || residues.is_empty() || (old.is_none() && new.is_none()),
            "发现多组暂存文件，无法确认归属"
        );
        // Only "new" is ever copied. Once "old" exists, staging must be complete.
        let from = old.as_ref().or(value.as_ref());
        let forward = from == ch.before.as_ref();
        ensure!(
            forward || from == ch.after.as_ref(),
            "恢复时发现其他修改，已保留现场"
        );
        let to = if forward { &ch.after } else { &ch.before };
        if old.is_some() {
            ensure!(
                // A named old file alone is reversible in either direction.
                // The old digest and full backup were checked above. Restore its
                // exact name first, then apply the normal pinned rollback if needed.
                (value.is_none() && (new.is_none() || &new == to))
                    || (new.is_none() && &value == to),
                "旧版暂存状态异常，已保留现场"
            );
        }
        let mut require_tag = false;
        if let Some(sha) = &new
            && &new != to
        {
            let expected = to.as_ref().context("不应存在新版暂存文件")?;
            let dest = checked_target(base, &ch.path, false)?;
            let m = safe_file(&temp(&dest, key, i, "new"))?;
            // Untagged legacy records require positive content evidence.
            require_tag = e.tagged || m.len() == 0;
            ensure!(
                m.is_file()
                    && (!require_tag || m.file_attributes() & FILE_ATTRIBUTE_TEMPORARY != 0),
                "无法证明暂存文件归属，已保留现场"
            );
            let input = if forward {
                checked_target(Path::new(&e.release), "project", false)?
            } else {
                backup.to_path_buf()
            };
            let source = open_input(&checked_target(&input, &ch.path, false)?)?;
            ensure!(
                file_hash(&source, Some((m.len(), sha)))? == *expected,
                "暂存来源摘要不符，已保留现场"
            );
        }
        // Do not adopt later changes on a path that needed no write at preview.
        let restored_by_move = value.is_none() && old == ch.before;
        rewrite.push(value != ch.before && !restored_by_move);
        if old.is_some() || new.is_some() {
            residues.push(Residue {
                index: i,
                dest: value.clone(),
                old,
                new,
                require_tag,
            });
        }
        if value != ch.before {
            pending.push(Change {
                path: ch.path.clone(),
                before: ch.before.clone(),
                after: value,
            });
        }
        if let Some(h) = &ch.before {
            files.insert(ch.path.clone(), h.clone());
        }
    }
    ensure!(digest(&files) == e.before, "原项目另有变化，请人工核对");
    Ok(Recovery {
        observed,
        pending,
        residues,
        rewrite,
    })
}
fn clear_residue(base: &Path, key: &str, e: &Entry, r: Residue) -> Result<()> {
    let dest = checked_target(base, &e.changes[r.index].path, false)?;
    let old = temp(&dest, key, r.index, "old");
    let new = temp(&dest, key, r.index, "new");
    ensure!(
        fingerprint(&dest)? == r.dest && fingerprint(&old)? == r.old,
        "暂存现场已变化，请重新核查"
    );
    if let Some(h) = r.old {
        ensure!(fingerprint(&new)? == r.new, "新版暂存已变化，已保留现场");
        if r.dest.is_none() && e.changes[r.index].before.is_some() {
            mv(&old, &dest)?;
            if fingerprint(&dest)?.as_ref() != Some(&h) {
                let _ = mv(&dest, &old);
                bail!("旧版暂存在恢复时发生变化");
            }
        } else {
            remove_verified(&old, &h, false)?;
        }
    }
    if let Some(h) = r.new {
        remove_verified(&new, &h, r.require_tag)?;
    }
    Ok(())
}
fn install(
    base: &Path,
    src: &Path,
    e: &Entry,
    key: &str,
    forward: bool,
    preview: &Value,
) -> Result<()> {
    let wanted = if forward { &e.after } else { &e.before };
    ensure!(digest(&scan(src, None)?) == *wanted, "待安装版本已变化");
    let rewrite = if preview["mode"] != "recover" {
        let expected = if forward { &e.before } else { &e.after };
        ensure!(
            digest(&scan(base, None)?) == *expected,
            "写入前原项目有变化"
        );
        None
    } else {
        let recovery = validate_recovery(base, src, key, e)?;
        ensure!(
            preview["observed"] == recovery.observed,
            "中断现场发生变化，请重新核查"
        );
        // Finish old staging operations before starting another recoverable copy.
        for r in recovery.residues {
            clear_residue(base, key, e, r)?;
        }
        Some(recovery.rewrite)
    };
    for (i, ch) in e.changes.iter().enumerate() {
        if rewrite.as_ref().is_some_and(|needed| !needed[i]) {
            continue;
        }
        let (from, to) = if forward {
            (&ch.before, &ch.after)
        } else {
            (&ch.after, &ch.before)
        };
        let dest = checked_target(base, &ch.path, to.is_some())?;
        let new = temp(&dest, key, i, "new");
        let old = temp(&dest, key, i, "old");
        ensure!(!old.try_exists()? && !new.try_exists()?, "暂存路径已占用");
        ensure!(
            &fingerprint(&dest)? == from,
            "文件已变化，停止写入 {}",
            ch.path
        );
        if to.is_some() {
            stage(src, &ch.path, &new)?;
            ensure!(&fingerprint(&new)? == to, "交付文件摘要发生变化");
            #[cfg(test)]
            crate::faults::point("file_staged");
        }
        if from.is_some() {
            mv(&dest, &old)?;
            #[cfg(test)]
            crate::faults::point("old_moved");
            if &fingerprint(&old)? != from {
                let _ = mv(&old, &dest);
                bail!("原文件在写入时发生变化");
            }
        }
        if to.is_some()
            && let Err(err) = mv(&new, &dest)
        {
            if from.is_some() {
                let _ = mv(&old, &dest);
            }
            return Err(err);
        }
        ensure!(&fingerprint(&dest)? == to, "写入后校验失败");
        #[cfg(test)]
        crate::faults::point("file_placed");
        if let Some(h) = from {
            remove_verified(&old, h, false)?;
        }
    }
    ensure!(&digest(&scan(base, None)?) == wanted, "最终项目摘要不一致");
    Ok(())
}
fn view(w: &Work, e: &Entry, key: &str, mode: &str) -> Result<Value> {
    let mut v = json!({"mode":mode,"deployment":key,"id":w.id,"rev":w.rev,"seq":e.seq,"project":e.project,
        "before":e.before,"after":e.after});
    if mode == "recover" {
        let recovery = validate_recovery(Path::new(&w.project), &backup(w, key), key, e)?;
        v["observed"] = json!(recovery.observed);
        v["changes"] = json!(recovery.pending);
    } else {
        v["changes"] = json!(e.changes);
    }
    v["token"] = json!(hash(serde_json::to_vec(&v)?));
    Ok(v)
}
pub fn run(q: &Value) -> Result<Value> {
    let c = store::db()?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root().join("deployment.lock"))?;
    lock.try_lock().context("其他生效操作进行中")?;
    let mode = text(q, "mode");
    let op = text(q, "op");
    let signature = hash(q.to_string());
    let mutation = q["cmd"] == "deploy";
    if mutation {
        ensure!(
            q["confirm"] == true && !op.is_empty() && op.len() <= 100,
            "需要确认目标项目和操作编号"
        );
        let prior: Option<(String, String)> = c
            .query_row("SELECT signature,body FROM ops WHERE id=?", [op], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        if let Some((s, b)) = prior {
            ensure!(s == signature, "操作号冲突");
            return Ok(serde_json::from_str(&b)?);
        }
    }
    let w = current(&c, q)?;
    let (e, mut key) = entry(&c, q, &w)?;
    let preview = view(&w, &e, &key, mode)?;
    if !mutation {
        return Ok(preview);
    }
    ensure!(q["token"] == preview["token"], "确认凭证已过期");
    let forward = mode == "apply";
    if forward {
        key = id();
        let target = backup(&w, &key);
        fs::create_dir_all(target.parent().context("备份目录无效")?)?;
        ensure!(
            digest(&scan(Path::new(&w.project), Some(&target))?) == e.before
                && digest(&scan(&target, None)?) == e.before,
            "原项目备份不一致，不会生效"
        );
    }
    let mut receipt =
        json!({"op":op,"id":w.id,"rev":w.rev,"mode":mode,"deployment":key,"state":"executing"});
    store::tx(|db| {
        let pinned = current(db, q)?;
        ensure!(
            pinned.status == w.status
                && pinned.published == w.published
                && pinned.change_scope == w.change_scope,
            "工作状态已变化"
        );
        if forward {
            ensure!(
                w.approval_seq == pinned.approval_seq
                    && w.candidate_seq == pinned.candidate_seq
                    && w.release_rules == pinned.release_rules
                    && w.project == pinned.project
                    && w.merge_token == pinned.merge_token
                    && w.evidence_token == pinned.evidence_token,
                "原项目、证据或验收许可已变化"
            );
            clearance::require_approval(db, &pinned, e.seq, false)?;
        }
        let occupied:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM deployments WHERE project=? COLLATE NOCASE AND id<>? AND status IN ('executing','interrupted'))",params![w.project,key],|r|r.get(0))?;
        ensure!(!occupied, "该项目有待核查的生效记录");
        db.execute("INSERT INTO deployments VALUES(?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET status=excluded.status",
            params![key,w.id,w.rev,w.project,"executing",serde_json::to_string(&e)?])?;
        db.execute(
            "INSERT INTO ops VALUES(?,?,?)",
            params![op, signature, receipt.to_string()],
        )?;
        store::record(db, &w, "deployment.started", receipt.clone())
    })?;
    #[cfg(test)]
    crate::faults::point("intent_durable");
    let src = if forward {
        PathBuf::from(&e.release).join("project")
    } else {
        backup(&w, &key)
    };
    let outcome = install(Path::new(&w.project), &src, &e, &key, forward, &preview);
    #[cfg(test)]
    crate::faults::point("files_durable");
    let state = if let Err(error) = outcome {
        receipt["error"] = json!(clean(&error.to_string()));
        "interrupted"
    } else if forward {
        "applied"
    } else {
        "restored"
    };
    receipt["state"] = json!(state);
    store::tx(|db| {
        db.execute(
            "UPDATE deployments SET status=? WHERE id=?",
            params![state, key],
        )?;
        db.execute(
            "UPDATE ops SET body=? WHERE id=?",
            params![receipt.to_string(), op],
        )?;
        store::record(db, &w, "deployment.finished", receipt.clone())
    })?;
    Ok(receipt)
}
pub fn list(c: &Connection, id: &str) -> Result<Value> {
    let mut stmt=c.prepare("SELECT id,rev,status,json_extract(entry,'$.seq'),json_extract(entry,'$.before'),json_extract(entry,'$.after') FROM deployments WHERE work=? ORDER BY rowid DESC")?;
    let rows=stmt.query_map([id],|r|Ok(json!({"deployment":r.get::<_,String>(0)?,"rev":r.get::<_,u64>(1)?,"state":r.get::<_,String>(2)?,"seq":r.get::<_,i64>(3)?,"before":r.get::<_,String>(4)?,"after":r.get::<_,String>(5)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!(rows))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const NAME: &str = r"子目录\file.bin";

    struct Case {
        dir: PathBuf,
        base: PathBuf,
        backup: PathBuf,
        release: PathBuf,
        key: String,
        entry: Entry,
    }
    impl Case {
        fn new(before: Option<&[u8]>, after: Option<&[u8]>) -> Result<Self> {
            let dir = env::temp_dir().join(format!("forge-stage-{}", id()));
            fs::create_dir(&dir)?;
            let base = dir.join("base");
            let backup = dir.join("backup");
            let release = dir.join("release").join("project");
            for (root, data) in [(&base, before), (&backup, before), (&release, after)] {
                fs::create_dir_all(root.join("子目录"))?;
                if let Some(bytes) = data {
                    fs::write(root.join(NAME), bytes)?;
                }
            }
            let entry = Entry {
                work: id(),
                rev: 1,
                seq: 1,
                project: base.display().to_string(),
                release: dir.join("release").display().to_string(),
                before: digest(&scan(&backup, None)?),
                after: digest(&scan(&release, None)?),
                changes: vec![Change {
                    path: NAME.to_owned(),
                    before: before.map(hash),
                    after: after.map(hash),
                }],
                tagged: true,
            };
            check_manifest(&entry, scan(&backup, None)?)?;
            Ok(Self {
                dir,
                base,
                backup,
                release,
                key: id(),
                entry,
            })
        }
        fn tmp(&self, kind: &str) -> PathBuf {
            temp(&self.base.join(NAME), &self.key, 0, kind)
        }
        fn partial(&self, bytes: &[u8]) -> Result<()> {
            create_stage(&self.tmp("new"))?.write_all(bytes)?;
            Ok(())
        }
        fn inspect(&self) -> Result<Recovery> {
            validate_recovery(&self.base, &self.backup, &self.key, &self.entry)
        }
        fn restore(&self, observed: &str) -> Result<()> {
            install(
                &self.base,
                &self.backup,
                &self.entry,
                &self.key,
                false,
                &json!({"mode":"recover","observed":observed}),
            )
        }
    }
    impl Drop for Case {
        fn drop(&mut self) {
            for path in [
                self.tmp("new"),
                self.tmp("old"),
                self.base.join("unrelated"),
                temp(&self.base.join(NAME), &self.key, 1, "new"),
            ] {
                let _ = fs::remove_file(path);
            }
            for root in [&self.base, &self.backup, &self.release] {
                let _ = fs::remove_file(root.join(NAME));
                let _ = fs::remove_dir(root.join("子目录"));
                let _ = fs::remove_dir(root);
            }
            let _ = fs::remove_dir(self.dir.join("release"));
            let _ = fs::remove_dir(&self.dir);
        }
    }

    #[test]
    fn interrupted_add_including_empty_and_cross_buffer_prefix() -> Result<()> {
        let payload = vec![0xa5; 131_073];
        let c = Case::new(None, Some(&payload))?;
        for len in [0, 1, 65_537, payload.len() - 1] {
            c.partial(&payload[..len])?;
            let plan = c.inspect()?;
            assert_eq!(plan.pending.len(), 1);
            assert_eq!(plan.pending[0].after, Some(hash(&payload[..len])));
            assert_eq!(plan.observed, digest(&scan(&c.base, None)?));
            c.restore(&plan.observed)?;
            assert!(!c.tmp("new").exists() && !c.base.join(NAME).exists());
        }
        Ok(())
    }

    #[test]
    fn interrupted_restore_proves_backup_prefix_without_release() -> Result<()> {
        for after in [Some(b"target".as_slice()), None] {
            let c = Case::new(Some(b"original"), after)?;
            install(
                &c.base,
                &c.release,
                &c.entry,
                &c.key,
                true,
                &json!({"mode":"apply"}),
            )?;
            if after.is_some() {
                assert_eq!(
                    safe_file(&c.base.join(NAME))?.file_attributes() & FILE_ATTRIBUTE_TEMPORARY,
                    0
                );
                fs::remove_file(c.release.join(NAME))?;
            }
            c.partial(b"ori")?;
            let plan = c.inspect()?;
            assert_eq!(plan.pending.len(), 2);
            c.restore(&plan.observed)?;
            assert_eq!(fs::read(c.base.join(NAME))?, b"original");
            assert!(c.inspect()?.pending.is_empty());
        }
        Ok(())
    }

    #[test]
    fn wrong_bytes_wrong_role_and_changed_source_are_preserved() -> Result<()> {
        let c = Case::new(Some(b"original"), Some(b"target"))?;
        let new = c.tmp("new");
        for bytes in [b"tap".as_slice(), b"ori", b"target!", b"tarGET"] {
            c.partial(bytes)?;
            assert!(c.inspect().is_err());
            assert_eq!(fs::read(&new)?, bytes);
            fs::remove_file(&new)?;
        }
        c.partial(b"tar")?;
        fs::write(c.release.join(NAME), b"tarnish")?;
        assert!(c.inspect().is_err());
        fs::write(c.release.join(NAME), b"target")?;
        fs::write(c.base.join("unrelated"), b"user")?;
        assert!(c.inspect().is_err());
        fs::remove_file(c.base.join("unrelated"))?;
        fs::rename(&new, c.tmp("old"))?;
        assert!(c.inspect().is_err());
        assert_eq!(fs::read(c.tmp("old"))?, b"tar");
        assert_eq!(fs::read(c.base.join(NAME))?, b"original");
        Ok(())
    }

    #[test]
    fn preview_and_cleanup_both_reject_replaced_prefix() -> Result<()> {
        let c = Case::new(Some(b"original"), Some(b"target"))?;
        c.partial(b"ta")?;
        let mut plan = c.inspect()?;
        fs::remove_file(c.tmp("new"))?;
        c.partial(b"tar")?;
        assert!(c.inspect().is_ok());
        assert!(c.restore(&plan.observed).is_err());
        assert!(clear_residue(&c.base, &c.key, &c.entry, plan.residues.remove(0)).is_err());
        assert_eq!(fs::read(c.tmp("new"))?, b"tar");
        Ok(())
    }

    #[test]
    fn legacy_record_requires_nonempty_evidence_and_exact_slot() -> Result<()> {
        let mut c = Case::new(Some(b"original"), Some(b"target"))?;
        let new = c.tmp("new");
        fs::write(&new, b"tar")?;
        assert!(c.inspect().is_err());
        let mut raw = serde_json::to_value(&c.entry)?;
        raw.as_object_mut().unwrap().remove("tagged");
        c.entry = serde_json::from_value(raw)?;
        let wrong = temp(&c.base.join(NAME), &c.key, 1, "new");
        fs::rename(&new, &wrong)?;
        assert!(c.inspect().is_err());
        fs::rename(&wrong, &new)?;
        c.restore(&c.inspect()?.observed)?;
        fs::write(&new, b"")?;
        assert!(c.inspect().is_err());
        assert!(new.exists());
        fs::write(&new, b"target")?;
        fs::rename(c.base.join(NAME), c.tmp("old"))?;
        fs::remove_file(c.release.join(NAME))?;
        c.restore(&c.inspect()?.observed)?;
        assert_eq!(fs::read(c.base.join(NAME))?, b"original");
        assert!(!new.exists() && !c.tmp("old").exists());
        Ok(())
    }

    #[test]
    fn old_slot_alone_is_reversible_only_with_an_exact_digest() -> Result<()> {
        for bytes in [b"original".as_slice(), b"target".as_slice()] {
            let c = Case::new(Some(b"original"), Some(b"target"))?;
            fs::rename(c.base.join(NAME), c.tmp("old"))?;
            fs::write(c.tmp("old"), b"other")?;
            assert!(c.inspect().is_err());
            assert_eq!(fs::read(c.tmp("old"))?, b"other");
            fs::write(c.tmp("old"), bytes)?;
            c.restore(&c.inspect()?.observed)?;
            assert_eq!(fs::read(c.base.join(NAME))?, b"original");
            assert!(!c.tmp("old").exists());
        }
        Ok(())
    }

    #[test]
    fn moved_old_requires_complete_new_and_consistent_manifest() -> Result<()> {
        let mut c = Case::new(Some(b"original"), Some(b"target"))?;
        c.partial(b"tar")?;
        fs::rename(c.base.join(NAME), c.tmp("old"))?;
        assert!(c.inspect().is_err());
        assert_eq!(fs::read(c.tmp("old"))?, b"original");
        assert_eq!(fs::read(c.tmp("new"))?, b"tar");
        fs::remove_file(c.tmp("new"))?;
        fs::write(c.base.join(NAME), b"target")?;
        c.restore(&c.inspect()?.observed)?;
        assert_eq!(fs::read(c.base.join(NAME))?, b"original");
        c.entry.changes[0].after = Some(hash(b"other"));
        assert!(check_manifest(&c.entry, scan(&c.backup, None)?).is_err());
        for path in [
            r"..\outside",
            r".git\index",
            r".env.local",
            "a:b",
            "a\0b",
            "a.",
        ] {
            assert!(check_path(path).is_err());
        }
        Ok(())
    }

    #[test]
    fn interrupted_deletion_in_both_directions_needs_no_recopy() -> Result<()> {
        for before in [true, false] {
            let bytes = b"only".as_slice();
            let c = Case::new(before.then_some(bytes), (!before).then_some(bytes))?;
            if !before {
                fs::write(c.base.join(NAME), bytes)?;
            }
            fs::rename(c.base.join(NAME), c.tmp("old"))?;
            let plan = c.inspect()?;
            assert_eq!(plan.rewrite, [false]);
            c.restore(&plan.observed)?;
            assert_eq!(c.base.join(NAME).exists(), before);
            assert!(!c.tmp("old").exists());
        }
        Ok(())
    }
}
