use crate::*;
use anyhow::Context;
use std::{
    io::{self, Write},
    os::windows::{io::AsRawHandle, process::CommandExt},
    process::{Command, Stdio},
    thread,
    time::Duration,
};
use store::*;
use windows_sys::Win32::{
    Foundation::{HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation},
    Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType},
};

// Stdio::null sets the child's standard streams, but Windows can also pass
// inheritable pipe writers as extra handles. Keep these writers local for
// every subsequent wake without closing them or touching e.g. a QA lease.
fn keep_output_pipes_local() -> io::Result<()> {
    for handle in [io::stdout().as_raw_handle(), io::stderr().as_raw_handle()] {
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            continue;
        }
        // SAFETY: borrowed process standard handles. Only change the inherit bit.
        if unsafe { GetFileType(handle) } == FILE_TYPE_PIPE
            && unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) } == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

pub fn ensure_running() -> Result<()> {
    let exe = env::current_exe()?.with_file_name("next-forge.exe");
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .read(true)
        .open(root().join("engine.lock"))?;
    if lock.try_lock().is_ok() {
        lock.unlock()?;
        keep_output_pipes_local().context("无法隔离工作主机的输出管道")?;
        Command::new(exe)
            .env_remove("FORGE_MISSION_TOKEN")
            .arg("--engine")
            .current_dir(root())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x08000000)
            .spawn()
            .context("无法启动工作主机")?;
    }
    Ok(())
}
pub fn close_controls(c: &rusqlite::Connection, w: &Work) -> Result<()> {
    c.execute("UPDATE tool_grants SET state='expired',preview='' WHERE work=? AND rev=? AND state IN ('pending','allow','deny')",rusqlite::params![w.id,w.rev])?;
    let changed=c.execute("UPDATE commands SET state=CASE state WHEN 'pending' THEN 'expired' ELSE 'unknown' END WHERE work=? AND rev=? AND state IN ('pending','sending')",rusqlite::params![w.id,w.rev])?;
    if changed > 0 {
        record(
            c,
            w,
            "control.unconfirmed",
            json!({"count":changed,"reason":"未发送或未确认，禁止跨轮补发"}),
        )?;
    }
    Ok(())
}
pub(crate) fn break_run(w: &Work, error: &str) -> Result<()> {
    edit(&w.id, w.rev, |c, t| {
        if !matches!(
            t.status.as_str(),
            "starting" | "running" | "stopping" | "publishing"
        ) {
            return Ok(());
        }
        t.error = clean(&clip(error, 3000));
        t.status = if t.status == "publishing" {
            "done"
        } else if t.sent {
            "unknown"
        } else {
            "failed"
        }
        .into();
        close_controls(c, t)?;
        record(
            c,
            t,
            "work.error",
            json!({"error":t.error,"status":t.status,"sent":t.sent}),
        )
    })
}
fn next() -> Result<Option<Work>> {
    next_on(&mut db()?)
}
pub(crate) fn next_on(conn: &mut rusqlite::Connection) -> Result<Option<Work>> {
    // If confirmation invalidated a snapshot, release the writer turn before
    // looking for an independent ticket or checking a repaired seal again.
    let mut interruptions = dispatch::Interruptions::default();
    let mut retry_queue_change = true;
    loop {
        let candidate = {
            let read = conn.transaction()?;
            interruptions.select(&read)?
        };
        let Some(candidate) = candidate else {
            return Ok(None);
        };
        if let Some(claimed) = claim(conn, &candidate, &mut interruptions)? {
            return Ok(Some(claimed));
        }
        // File interruptions advance a bounded per-input state. Give an
        // unrelated queue or approval edit one ordinary fresh selection.
        if !interruptions.interrupted {
            if !retry_queue_change {
                return Ok(None);
            }
            retry_queue_change = false;
        }
    }
}
pub(crate) fn claim(
    conn: &mut rusqlite::Connection,
    candidate: &dispatch::Selection,
    interruptions: &mut dispatch::Interruptions,
) -> Result<Option<Work>> {
    tx_on(conn, |c| {
        let Some(mut w) = candidate.confirm_with(c, interruptions)? else {
            return Ok(None);
        };
        w.status = if w.status == "sealing" {
            "publishing"
        } else {
            "starting"
        }
        .into();
        w.instance = crate::id();
        w.run_ms = now();
        let mut event = json!({"instance":w.instance,"phase":w.status,"schedule":w.schedule});
        if w.status == "starting" && !w.approved_inputs.is_empty() {
            event["approvedInputs"] = json!(w.approved_inputs);
        }
        crate::mission::claim_entry(c, &w)?;
        record(c, &w, "instance.claimed", event)?;
        save(c, &mut w)?;
        Ok(Some(w))
    })
}
pub(crate) fn measure(w: &Work, recovered: bool) -> Result<()> {
    if w.writable() {
        match workspace::measure(w) {
            Ok(mut v) => edit(&w.id, w.rev, |c, t| {
                v["afterRecovery"] = json!(recovered);
                t.digest = text(&v, "digest").into();
                record(c, t, "files.measured", v)
            })?,
            Err(e) => edit(&w.id, w.rev, |c, t| {
                record(
                    c,
                    t,
                    "files.unavailable",
                    json!({"error":clean(&e.to_string())}),
                )
            })?,
        }
    }
    Ok(())
}
pub(crate) fn run(w: &Work) -> Result<()> {
    if w.status == "publishing" {
        let evidence = if w.evidence_token.is_empty() {
            None
        } else {
            Some(assurance::enforce(w)?)
        };
        let mut release = if w.merge_token.is_empty() {
            json!({"path":workspace::publish(w)?,"digest":w.digest})
        } else {
            workspace::merge::publish(w)?
        };
        if let Some(proof) = evidence {
            release["evidence"] = proof;
        }
        let manifest = PathBuf::from(text(&release, "path")).join("MANIFEST.json");
        release["manifest"] = json!(hash(fs::read(manifest)?));
        return edit(&w.id, w.rev, |c, t| {
            clearance::check_contract(c, t)?;
            ensure!(
                t.release_rules == w.release_rules
                    && t.change_scope == w.change_scope
                    && t.instance == w.instance
                    && t.status == "publishing",
                "封存版本已变更"
            );
            t.published = text(&release, "path").into();
            t.error.clear();
            if let Some(policy) = &t.release_rules {
                ensure!(
                    !policy.require_evidence || release["evidence"].is_object(),
                    "验收要求完整证据"
                );
                release["policy"] = json!(policy.fingerprint());
                release["combined"] = json!(!w.merge_token.is_empty());
                record(c, t, "release.staged", release)?;
                t.candidate_seq = c.last_insert_rowid();
                t.approval_seq = 0;
                t.status = "review".into();
                return Ok(());
            }
            t.status = "released".into();
            record(
                c,
                t,
                if t.merge_token.is_empty() {
                    "release.ready"
                } else {
                    "release.combined"
                },
                release,
            )
        });
    }
    workspace::prepare(w)?;
    let monitor_dir = watch::start(w);
    let r = driver::run(w);
    drop(monitor_dir);
    monitor::finish(w);
    lab::reclaim(w);
    measure(w, false)?;
    let (status, msg) = r?;
    edit(&w.id, w.rev, |c, t| {
        close_controls(c, t)?;
        t.status = status.to_string();
        t.error = msg;
        record(
            c,
            t,
            "work.end",
            json!({"status":status,"elapsedMs":now()-t.run_ms,"message":t.error}),
        )
    })
}
pub fn serve() -> Result<()> {
    let mut lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root().join("engine.lock"))?;
    if lock.try_lock().is_err() {
        return Ok(());
    }
    lock.set_len(0)?;
    writeln!(lock, "{}", std::process::id())?;
    // Drop the read snapshot before starting any repair transactions.
    let interrupted = {
        let c = db()?;
        store::work_rows(&c,
            "SELECT id,status,body FROM works WHERE status IN ('starting','running','stopping','publishing') ORDER BY updated,id")?.0
    };
    for w in interrupted {
        if matches!(w.status.as_str(), "starting" | "running" | "stopping") {
            watch::interrupted(&w);
            monitor::finish(&w);
            lab::reclaim(&w);
            if w.sent {
                measure(&w, true)?;
            }
        }
        if matches!(
            w.status.as_str(),
            "starting" | "running" | "stopping" | "publishing"
        ) {
            break_run(&w, "主机上次中断，未收到完整结束凭证。请核查后再继续")?;
        }
    }
    let max: usize = env::var("NEXT_FORGE_PARALLEL")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(4)
        .clamp(1, 32);
    let mut jobs: Vec<thread::JoinHandle<()>> = vec![];
    let mut idle = 0;
    let mut verifier: Option<thread::JoinHandle<()>> = None;
    let mut health = pressure::Watch::new();
    loop {
        jobs.retain(|t| !t.is_finished());
        // No model holds a runner while waiting for another work or for the partner.
        if let Err(e) = mission::tick() {
            let _ = fs::write(root().join("mission-error.txt"), clean(&format!("{e:#}")));
        }
        if jobs.len() < max
            && let Some(w) = next()?
        {
            jobs.push(thread::spawn(move || {
                let outcome = std::panic::catch_unwind(|| run(&w))
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("执行线程异常退出")));
                if let Err(e) = outcome
                    && let Err(fatal) = break_run(&w, &format!("{e:#}"))
                {
                    let _ = fs::write(root().join("engine-error.txt"), clean(&fatal.to_string()));
                    std::process::exit(1);
                }
            }));
            idle = 0;
            continue;
        }
        health.tick(jobs.len());
        if verifier.as_ref().is_some_and(|t| t.is_finished()) {
            let _ = verifier.take().unwrap().join();
        }
        if verifier.is_none() && mission::verification::waiting(&db()?)? {
            verifier = Some(thread::spawn(mission::verification::drive));
        }
        if jobs.is_empty() && verifier.is_none() {
            idle += 1;
        } else {
            idle = 0;
        }
        if idle >= 120 {
            let c = db()?;
            // A team can be idle for nearly ten minutes with a valid next
            // turn. Keep polling normally, without reserving a runner or
            // delaying other work. A hard turn cap cannot expire by waiting.
            if mission::team_window_waiting(&c)? {
                idle = 0;
            } else {
                lock.unlock()?;
                // Include a window wait created just before releasing the
                // lock. The submitting process may have observed us alive.
                if dispatch::next(&c)?.is_some()
                    || mission::verification::waiting(&c)?
                    || mission::team_window_waiting(&c)?
                {
                    ensure_running()?;
                }
                return Ok(());
            }
        }
        thread::sleep(Duration::from_millis(180));
    }
}
