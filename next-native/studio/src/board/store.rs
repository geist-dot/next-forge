use super::*;
pub fn put(home: &Path, bytes: &[u8]) -> Result<Blob> {
    ensure!(bytes.len() <= 16 * 1024 * 1024, "piece over 16 MiB");
    let b = Blob {
        sha: hash(bytes),
        bytes: bytes.len(),
    };
    let file = home.join("objects").join(&b.sha);
    match fs::read(&file) {
        Ok(saved) => ensure!(saved == bytes, "object altered"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => atomic(&file, bytes)?,
        Err(e) => return Err(e.into()),
    }
    Ok(b)
}
pub fn get(home: &Path, b: &Blob) -> Result<Vec<u8>> {
    let data = fs::read(home.join("objects").join(&b.sha))?;
    ensure!(
        data.len() == b.bytes && hash(&data) == b.sha,
        "object digest failed"
    );
    Ok(data)
}
pub fn atomic(p: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = p.with_file_name(format!(".next-{}-{}.tmp", std::process::id(), now()));
    let mut f = File::create_new(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    #[cfg(windows)]
    if p.file_name().is_some_and(|n| n == "board.nx") {
        handles::release(p);
        fs::rename(&tmp, p)?;
        handles::remember(p, f);
        return Ok(());
    }
    drop(f);
    fs::rename(&tmp, p)?;
    Ok(())
}
pub fn init(home: &Path, project: Option<&Path>) -> Result<()> {
    ensure!(!home.exists(), "choose a new state directory");
    let original = project.map(|p| p.canonicalize()).transpose()?;
    if let Some(p) = &original {
        ensure!(p.is_dir(), "expected project directory");
        let parent = home
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .canonicalize()?;
        ensure!(
            !parent.starts_with(p),
            "state must be outside the original project"
        );
    }
    fs::create_dir(home)?;
    fs::create_dir(home.join("objects"))?;
    fs::create_dir(home.join("documents"))?;
    let base = match &original {
        Some(p) => snapshot(home, p)?,
        None => Map::new(),
    };
    let mut b = Board {
        base,
        original,
        ..Default::default()
    };
    b.seq = 1;
    save(home, &b)?;
    File::create_new(home.join("writer.lock"))?;
    Ok(())
}
// One move-only decode cache for small, immediately consecutive commands.
// Validate every byte from disk first, including after another writer replaced the file.
static RECENT: std::sync::Mutex<Option<([u8; 32], Board)>> = std::sync::Mutex::new(None);
fn write_verified(h: &Path, magic: &[u8], data: &[u8]) -> Result<[u8; 32]> {
    let digest: [u8; 32] = Sha256::digest(data).into();
    let mut out = Vec::with_capacity(data.len() + 40);
    out.extend_from_slice(magic);
    out.extend_from_slice(&digest);
    out.extend_from_slice(data);
    atomic(&h.join("board.nx"), &out)?;
    Ok(digest)
}
pub(super) fn commit_bytes(h: &Path, magic: &[u8], data: &[u8]) -> Result<()> {
    write_verified(h, magic, data).map(|_| ())
}
pub(super) fn save(home: &Path, b: &Board) -> Result<()> {
    let data = serde_json::to_vec(b)?;
    if data.len() > pages::THRESHOLD && b.areas.len() > 1 {
        pages::publish(home, b.clone(), None, false)
    } else {
        commit_bytes(home, b"NEXTDB02", &data)
    }
}
fn read(home: &Path, scope: Option<&str>) -> Result<(Board, Option<pages::View>)> {
    #[cfg(windows)]
    let raw = handles::read(&home.join("board.nx"))?;
    #[cfg(not(windows))]
    let raw = fs::read(home.join("board.nx"))?;
    ensure!(
        raw.len() >= 40 && Sha256::digest(&raw[40..])[..] == raw[8..40],
        "state truncated or damaged"
    );
    if &raw[..8] == pages::MAGIC {
        let (b, index) = pages::read(home, &raw[40..], scope)?;
        Ok((b, Some(index)))
    } else {
        ensure!(&raw[..8] == b"NEXTDB02", "unknown storage format");
        if raw.len() <= pages::THRESHOLD + 40
            && let Ok(mut guard) = RECENT.try_lock()
            && let Some((d, b)) = guard.take()
            && d[..] == raw[8..40]
        {
            return Ok((b, None));
        }
        Ok((serde_json::from_slice(&raw[40..])?, None))
    }
}
pub fn load(home: &Path) -> Result<Board> {
    Ok(read(home, None)?.0)
}
pub fn context(home: &Path, actor: &str, scope: &str, budget: usize, pull: &[String]) -> Result<V> {
    read(home, Some(scope))?
        .0
        .assemble(home, actor, scope, budget, pull)
}
fn writer(home: &Path) -> Result<File> {
    let lock = File::options()
        .read(true)
        .write(true)
        .open(home.join("writer.lock"))?;
    lock.lock()?;
    Ok(lock)
}
pub fn partition(home: &Path) -> Result<bool> {
    let _lock = writer(home)?;
    let (b, view) = read(home, None)?;
    if view.is_some()
        || b.areas.len() < 2
        || fs::metadata(home.join("board.nx"))?.len() <= pages::THRESHOLD as u64 + 40
    {
        return Ok(false);
    }
    pages::publish(home, b, None, false)?;
    Ok(true)
}
pub fn storage(home: &Path, scope: Option<&str>) -> Result<V> {
    let raw = fs::read(home.join("board.nx"))?;
    ensure!(
        raw.len() >= 40 && Sha256::digest(&raw[40..])[..] == raw[8..40],
        "state damaged"
    );
    if &raw[..8] == pages::MAGIC {
        return pages::sizes(home, &raw[40..], scope);
    }
    ensure!(&raw[..8] == b"NEXTDB02", "unknown storage format");
    Ok(json!({"format":"NEXTDB02","rootBytes":raw.len(),"pageReadBytes":0}))
}
pub fn checkpoint(home: &Path) -> Result<V> {
    let _lock = writer(home)?;
    let (b, view) = read(home, None)?;
    ensure!(view.is_some(), "single snapshot already compact");
    let seq = b.seq;
    let old = storage(home, None)?;
    let backup = format!("snapshot-{}-{}.nx", seq, now());
    let bytes = fs::read(home.join("board.nx"))?;
    atomic(&home.join(&backup), &bytes)?;
    pages::publish(home, b, None, true)?;
    ensure!(load(home)?.seq == seq, "checkpoint verification failed");
    Ok(
        json!({"seq":seq,"verified":true,"retainedOldGeneration":true,"backup":backup,"old":old,"current":storage(home,None)?}),
    )
}
pub(super) fn scoped<T>(
    home: &Path,
    scope: Option<&str>,
    exec: impl FnOnce(&mut Board) -> Result<T>,
) -> Result<T> {
    let _lock = writer(home)?;
    let (mut b, view) = read(home, scope)?;
    let before = b.seq;
    let out = exec(&mut b)?;
    if b.seq != before {
        if view.is_some() {
            pages::publish(home, b, view, false)?
        } else {
            let data = serde_json::to_vec(&b)?;
            if data.len() > pages::THRESHOLD && b.areas.len() > 1 {
                pages::publish(home, b, None, false)?;
            } else {
                let digest = write_verified(home, b"NEXTDB02", &data)?;
                if data.len() <= pages::THRESHOLD
                    && b.events.last().is_some_and(|e| e["op"] == "start")
                    && let Ok(mut guard) = RECENT.try_lock()
                {
                    *guard = Some((digest, b));
                }
            }
        }
    }
    Ok(out)
}
#[cfg(test)]
pub fn transaction<T>(home: &Path, exec: impl FnOnce(&mut Board) -> Result<T>) -> Result<T> {
    scoped(home, None, exec)
}
#[cfg(feature = "online")]
pub(crate) fn check_ticket(home: &Path, scope: &str, ticket: &str) -> Result<()> {
    let b = read(home, Some(scope))?.0;
    ensure!(b.active_ticket(ticket)?.1 == scope, "stale ticket");
    Ok(())
}
#[cfg(any(feature = "online", test))]
pub(crate) fn transport_failure(
    home: &Path,
    scope: &str,
    ticket: &str,
    status: &str,
    attempts: usize,
) -> Result<()> {
    scoped(home, Some(scope), |b| {
        let f = b.flights.get_mut(ticket).context("missing flight")?;
        ensure!(
            f.scope == scope && f.status == "running",
            "already resolved"
        );
        ensure!(
            matches!(
                status,
                "not_sent" | "connect_failed" | "received_unapplied" | "unknown"
            ),
            "invalid state"
        );
        f.status = status.into();
        f.manifest["attempts"] = json!(attempts);
        if matches!(status, "not_sent" | "connect_failed") {
            let a = b.areas.get_mut(scope).context("missing scope")?;
            a.used = a.used.checked_sub(1).context("invalid quota")?;
            if let Some(trigger) = f.manifest["trigger"].as_str()
                && let Some(m) = b.mail.get_mut(trigger)
            {
                m.states.remove("activated");
            }
            if let Some(item) = b.items.get_mut(&format!("input-{ticket}")) {
                item.active = false;
            }
        }
        b.seq += 1;
        b.events.push(json!({"seq":b.seq,"time":now(),"actor":USER,"op":"transport_failure","scope":scope,"reference":ticket,"status":status,"attempts":attempts}));
        Ok(())
    })
}
pub fn batch(home: &Path, actor: &str, commands: &[V]) -> Result<Vec<V>> {
    let only = commands
        .first()
        .and_then(|v| v["scope"].as_str())
        .filter(|s| {
            commands.iter().all(|v| {
                v["scope"] == *s
                    && matches!(
                        v["op"].as_str(),
                        Some("post" | "propose" | "start" | "verify" | "adopt")
                    )
            })
        });
    scoped(home, only, |b| {
        commands.iter().map(|v| b.execute(home, actor, v)).collect()
    })
}
#[cfg(any(feature = "online", test))]
pub fn commit_reply(home: &Path, scope: &str, ticket: &str, reply: &V) -> Result<V> {
    let local = reply["calls"].as_array().is_some_and(|list| {
        list.iter().all(|call| {
            matches!(
                call["command"]["op"].as_str(),
                Some(
                    "post" | "propose" | "read_file" | "read_item" | "adopt" | "verify" | "catalog"
                )
            )
        })
    });
    scoped(home, local.then_some(scope), |b| {
        ensure!(
            b.flights.get(ticket).is_some_and(|f| f.scope == scope),
            "scope mismatch"
        );
        b.record(home, ticket, reply)
    })
}
#[cfg(any(feature = "online", test))]
pub fn reserve_checked<T>(
    home: &Path,
    request: Request<'_>,
    render: impl FnOnce(V) -> Result<T>,
) -> Result<T> {
    let ticket = request.ticket;
    let only = request.trigger.is_none().then_some(request.scope);
    scoped(home, only, |b| {
        let packet = b.reserve(home, request)?;
        let out = render(packet)?;
        b.active_ticket(ticket)?;
        Ok(out)
    })
}
