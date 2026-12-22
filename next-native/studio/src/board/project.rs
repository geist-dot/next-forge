//! The model can create proposals only. Local operator materializes or applies a verified release.
use super::*;
pub(super) fn safe(p: &str) -> Result<()> {
    ensure!(
        !p.is_empty()
            && p.len() <= 500
            && !p
                .chars()
                .any(|c| c.is_control() || "\\:*?\"<>|".contains(c)),
        "invalid relative path"
    );
    for part in p.split('/') {
        let s = part.to_ascii_lowercase();
        let stem = s.split('.').next().unwrap_or("").trim_end();
        ensure!(!s.contains('~'), "short path aliases are unsupported");
        ensure!(
            !s.is_empty()
                && !s.ends_with(['.', ' '])
                && !s.starts_with(".env")
                && ![
                    ".git",
                    ".codex",
                    ".ssh",
                    ".aws",
                    "auth.json",
                    "credentials.json",
                    ".npmrc",
                    ".svn",
                    "node_modules",
                    "target"
                ]
                .contains(&s.as_str())
                && !s.ends_with(".pem")
                && !s.ends_with(".key")
                && !["aux", "con", "nul", "prn", "conin$", "conout$"].contains(&stem)
                && !((stem.starts_with("com") || stem.starts_with("lpt")) && stem.len() == 4),
            "unsupported or reserved path {p}"
        );
    }
    Ok(())
}
fn check_nolink(m: &fs::Metadata) -> Result<()> {
    ensure!(!m.file_type().is_symlink(), "link rejected");
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(m.file_attributes() & 0x400 == 0, "reparse point rejected");
    }
    Ok(())
}
fn check_file(root: &Path, p: &str) -> Result<PathBuf> {
    safe(p)?;
    check_nolink(&root.symlink_metadata()?)?;
    let mut path = root.to_path_buf();
    for name in p.split('/') {
        path.push(name);
        match path.symlink_metadata() {
            Ok(m) => check_nolink(&m)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(path)
}
pub fn snapshot(home: &Path, root: &Path) -> Result<Map<String, Blob>> {
    let mut data = Map::new();
    let mut seen = Set::new();
    let mut dirs = vec![root.to_path_buf()];
    let mut total = 0;
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            let rel = path
                .strip_prefix(root)?
                .to_str()
                .context("non-UTF8 project path")?
                .replace('\\', "/");
            if safe(&rel).is_err() {
                continue;
            }
            let meta = path.symlink_metadata()?;
            check_nolink(&meta)?;
            ensure!(
                seen.insert(rel.to_lowercase()) && seen.len() <= 100000,
                "ambiguous or excessive paths"
            );
            if meta.is_dir() {
                dirs.push(path);
                continue;
            }
            total += meta.len();
            ensure!(
                meta.is_file() && meta.len() <= 16 * 1024 * 1024 && total <= 512 * 1024 * 1024,
                "unsupported file size or type"
            );
            data.insert(rel, put(home, &fs::read(path)?)?);
        }
    }
    Ok(data)
}
impl Board {
    fn selected(&self, scope: &str) -> Result<Map<String, Blob>> {
        let a = self.area(scope)?;
        let mut current = Map::new();
        for path in &a.files {
            if let Some(item) = self.chosen.get(path) {
                let n = self.items.get(&item.item).context("selection not found")?;
                ensure!(
                    item.rev == a.rev
                        && n.scope == scope
                        && self.valid_item(&item.item)
                        && self.allowed(&item.by, scope, "adopt"),
                    "stale adoption at {path}"
                );
                current.insert(path.clone(), n.data.clone());
            } else if let Some(base) = self.base.get(path) {
                current.insert(path.clone(), base.clone());
            }
        }
        Ok(current)
    }
    #[cfg(any(feature = "online", test))]
    pub(super) fn files(&self, home: &Path, who: &str, scope: &str, requested: &str) -> Result<V> {
        self.right(who, scope, "inspect")?;
        let a = self.area(scope)?;
        ensure!(
            a.gate != "hold" && a.files.contains(requested),
            "outside file scope"
        );
        let map = self.selected(scope)?;
        let Some(b) = map.get(requested) else {
            return Ok(json!({"path":requested,"sha256":"new"}));
        };
        Ok(json!({"path":requested,"sha256":b.sha,"text":String::from_utf8(get(home,b)?)?}))
    }
    fn verify_files(&self, home: &Path, scope: &str) -> Result<(String, Map<String, Blob>, usize)> {
        let a = self.area(scope)?;
        ensure!(a.gate == "open", "scope held");
        let files = self.selected(scope)?;
        for b in files.values() {
            get(home, b)?;
        }
        ensure!(!a.must.is_empty(), "explicit acceptance tests required");
        for test in &a.must {
            let p = field(test, "path")?;
            let obj = files
                .get(p)
                .with_context(|| format!("missing required file {p}"))?;
            let data = get(home, obj)?;
            let pass = match field(test, "check")? {
                "sha256" => field(test, "value")? == obj.sha,
                "exists" => true,
                "contains" => std::str::from_utf8(&data)?.contains(field(test, "value")?),
                "absent" => !std::str::from_utf8(&data)?.contains(field(test, "value")?),
                "equals" => data == field(test, "value")?.as_bytes(),
                "json" => {
                    serde_json::from_slice::<V>(&data)?.pointer(field(test, "pointer")?)
                        == test.get("value")
                        && test.get("value").is_some()
                }
                _ => bail!("unknown test"),
            };
            ensure!(pass, "acceptance failed {p} {}", test["check"]);
        }
        let digest = hash(serde_json::to_vec(&(scope, a.rev, &files, &a.must))?);
        Ok((digest, files, a.must.len()))
    }
    pub(super) fn project(&mut self, home: &Path, actor: &str, op: &str, v: &V) -> Result<V> {
        let scope = field(v, "scope")?;
        let a = self.area(scope)?;
        ensure!(a.gate == "open", "scope restricted");
        match op {
            "propose" => {
                let who = if actor == USER {
                    field(v, "session")?
                } else {
                    actor
                };
                self.right(who, scope, "write")?;
                let path = field(v, "path")?;
                ensure!(a.files.contains(path), "path not granted");
                let actual = if let Some(k) = self.chosen.get(path) {
                    self.items[&k.item].data.sha.as_str()
                } else {
                    self.base.get(path).map_or("new", |b| b.sha.as_str())
                };
                ensure!(field(v, "base")? == actual, "base changed");
                let data = put(home, v["text"].as_str().context("missing text")?.as_bytes())?;
                let key = id(v, "id")?;
                let (deps, via) = if let Some(t) = v["ticket"].as_str() {
                    ensure!(self.active_ticket(t)? == (who, scope), "wrong ticket");
                    let f = &self.flights[t];
                    (f.inputs.clone(), f.via.clone())
                } else {
                    (vec![], vec![])
                };
                let version = self
                    .items
                    .values()
                    .filter(|n| n.path.as_deref() == Some(path))
                    .count() as u64
                    + 1;
                let n = Item {
                    author: who.into(),
                    scope: scope.into(),
                    kind: "artifact".into(),
                    seq: self.seq,
                    time: now(),
                    data,
                    version,
                    topic: path.into(),
                    deps,
                    via,
                    active: true,
                    late: false,
                    path: Some(path.into()),
                };
                self.remember(key, n)
            }
            "adopt" => {
                let who = if actor == USER {
                    field(v, "session")?
                } else {
                    actor
                };
                self.right(who, scope, "adopt")?;
                let key = field(v, "id")?;
                let item = self.items.get(key).context("unknown candidate")?;
                ensure!(
                    item.scope == scope
                        && self.visible(who, scope, key).is_some()
                        && item.data.sha == field(v, "sha256")?,
                    "candidate stale, not authorized, or altered"
                );
                let path = item
                    .path
                    .as_ref()
                    .context("expected file proposal")?
                    .clone();
                ensure!(
                    a.files.contains(&path) && item.kind == "artifact",
                    "invalid selection"
                );
                let previous = self.chosen.get(&path);
                if let Some(p) = previous {
                    ensure!(v["replaces"] == p.item, "explicit selection conflict")
                }
                get(home, &item.data)?;
                self.chosen.insert(
                    path.clone(),
                    Selected {
                        item: key.into(),
                        by: who.into(),
                        rev: a.rev,
                    },
                );
                self.proof.remove(scope);
                Ok(json!({"id":key,"path":path}))
            }
            "verify" | "release" => {
                self.right(
                    actor,
                    scope,
                    if op == "verify" { "inspect" } else { "release" },
                )?;
                let (sha, files, passed) = self.verify_files(home, scope)?;
                if op == "verify" {
                    self.proof.insert(scope.into(), sha.clone());
                    return Ok(json!({"passed":passed,"proof":sha}));
                }
                ensure!(
                    self.proof.get(scope) == Some(&sha) && field(v, "proof")? == sha,
                    "fresh verification required"
                );
                let k = id(v, "id")?;
                ensure!(!self.releases.contains_key(&k), "release exists");
                let r = json!({"id":k,"scope":scope,"proof":sha,"files":files,"passed":passed,"by":actor});
                self.releases.insert(k, r.clone());
                Ok(r)
            }
            _ => bail!("unknown project operation"),
        }
    }
    fn release_files(&self, home: &Path, ids: &[String]) -> Result<Map<String, Blob>> {
        ensure!(!ids.is_empty(), "select a release");
        let mut files = self.base.clone();
        let mut scopes = Set::new();
        for id in ids {
            let r = self.releases.get(id).context("unknown release")?;
            let scope = field(r, "scope")?;
            self.right(field(r, "by")?, scope, "release")?;
            ensure!(scopes.insert(scope), "duplicate scope");
            let (digest, current, _) = self.verify_files(home, scope)?;
            ensure!(
                r["proof"] == digest && self.proof.get(scope) == Some(&digest),
                "release changed"
            );
            files.extend(current);
        }
        Ok(files)
    }
    pub fn export(&self, home: &Path, ids: &[String], output: &Path) -> Result<V> {
        let files = self.release_files(home, ids)?;
        ensure!(!output.exists(), "use a new isolated output directory");
        let parent = output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .canonicalize()?;
        ensure!(
            !parent.starts_with(home.canonicalize()?)
                && !self
                    .original
                    .as_ref()
                    .is_some_and(|p| parent.starts_with(p)),
            "output must be independent"
        );
        let temp = parent.join(format!(".next-export-{}", now()));
        fs::create_dir(&temp)?;
        for (path, b) in &files {
            let target = check_file(&temp, path)?;
            fs::create_dir_all(target.parent().unwrap())?;
            let mut f = File::create_new(target)?;
            f.write_all(&get(home, b)?)?;
            f.sync_all()?;
        }
        fs::rename(temp, output)?;
        Ok(
            json!({"files":files.len(),"directory":output,"digest":hash(serde_json::to_vec(&files)?)}),
        )
    }
    fn changes(&self, home: &Path, ids: &[String]) -> Result<Map<String, Blob>> {
        let mut files = self.release_files(home, ids)?;
        files.retain(|p, b| self.base.get(p) != Some(b));
        Ok(files)
    }
    pub fn preview(&self, home: &Path, ids: &[String]) -> Result<V> {
        let changes = self.changes(home, ids)?;
        ensure!(!changes.is_empty(), "empty change set");
        let root = self.original.as_ref().context("no original project")?;
        for p in changes.keys() {
            ensure!(
                disk(root, p)? == self.base.get(p).map(|b| b.sha.clone()),
                "user change: {p}"
            )
        }
        let review = json!({"root":root,"changes":changes,"releases":ids,"seq":self.seq});
        Ok(json!({"preview":review,"confirm":hash(serde_json::to_vec(&review)?)}))
    }
}
fn disk(root: &Path, p: &str) -> Result<Option<String>> {
    let path = check_file(root, p)?;
    if !path.try_exists()? {
        return Ok(None);
    }
    ensure!(
        fs::metadata(&path)?.len() <= 16 * 1024 * 1024,
        "changed size"
    );
    Ok(Some(hash(fs::read(path)?)))
}

/// Only a local CLI action with the preview digest can enter this function.
pub fn apply(home: &Path, ids: &[String], token: &str, rollback: bool) -> Result<V> {
    let lock = File::options()
        .read(true)
        .write(true)
        .open(home.join("writer.lock"))?;
    lock.lock()?;
    let mut b = load(home)?;
    let changes: Map<String, Blob>;
    if rollback {
        let log = b.pending_write.as_ref().context("no pending recovery")?;
        ensure!(log["confirm"] == token, "wrong recovery confirmation");
        changes = serde_json::from_value(log["preview"]["changes"].clone())?;
    } else {
        ensure!(b.pending_write.is_none(), "recover prior write first");
        let preview = b.preview(home, ids)?;
        ensure!(preview["confirm"] == token, "confirmation expired");
        changes = b.changes(home, ids)?;
        b.pending_write = Some(preview);
        b.seq += 1;
        store::save(home, &b)?;
    }
    let root = b.original.as_ref().context("missing original")?;
    for (p, new) in &changes {
        let old = b.base.get(p);
        let current = disk(root, p)?;
        let (before, after) = if rollback {
            (Some(new), old)
        } else {
            (old, Some(new))
        };
        if current == after.map(|x| x.sha.clone()) {
            continue;
        }
        ensure!(
            current == before.map(|x| x.sha.clone()),
            "conflict during write at {p}; kept journal"
        );
        let path = check_file(root, p)?;
        if let Some(obj) = after {
            let data = get(home, obj)?;
            fs::create_dir_all(path.parent().unwrap())?;
            ensure!(current == disk(root, p)?, "concurrent user edit");
            if before.is_some() {
                atomic(&path, &data)?
            } else {
                let mut f = File::create_new(&path)?;
                f.write_all(&data)?;
                f.sync_all()?;
            }
        } else {
            fs::remove_file(&path)?
        }
        ensure!(
            disk(root, p)? == after.map(|x| x.sha.clone()),
            "write mismatch"
        );
    }
    b.pending_write = None;
    b.seq += 1;
    b.events.push(json!({"seq":b.seq,"time":now(),"actor":USER,"op":if rollback{"recover_write"}else{"confirmed_write"},"proof":token}));
    store::save(home, &b)?;
    Ok(json!({"restored":rollback,"files":changes.len()}))
}
