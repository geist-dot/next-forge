//! Only included in the lib test executable. Exit bypasses Rust destructors and
//! SQLite close, while an independent parent checks the reopened database.
use crate::{store::*, *};
use rusqlite::params;
use std::{
    collections::BTreeMap, os::windows::process::CommandExt, process::Command, sync::OnceLock,
    time::Instant,
};
static ARMED: OnceLock<String> = OnceLock::new();
pub(super) fn point(site: &str) {
    if ARMED.get().is_some_and(|p| p == site) {
        std::process::exit(86);
    }
}
fn isolated() -> Result<()> {
    let path = root().canonicalize()?;
    let allowed = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("qa-results")
        .canonicalize()?;
    ensure!(
        path.starts_with(allowed) && path.join("crash.test").is_file(),
        "isolated test root required"
    );
    Ok(())
}
#[test]
fn worker() -> Result<()> {
    let Ok(s) = env::var("NEXT_FORGE_TEST_CHILD") else {
        return Ok(());
    };
    isolated()?;
    let v: Value = serde_json::from_str(&s)?;
    let q = &v["request"];
    ARMED.set(text(&v, "point").into()).unwrap();
    match text(q, "cmd") {
        "deploy" => {
            workspace::deploy::run(q)?;
        }
        "claim" => {
            let w = load(&db()?, text(q, "id"))?;
            ensure!(
                report::claim_control(&w, text(q, "op"), text(q, "value"))?,
                "control not claimed"
            );
            // The test sink is intentionally outside the command transaction.
            fs::write(root().join(text(q, "op")), text(q, "value"))?;
            point("external_effect");
        }
        _ => {
            apply(q)?;
        }
    }
    point("returned");
    anyhow::bail!("fault not reached {}", v["point"])
}
fn interrupt(q: &Value, site: &str) -> Result<()> {
    let child = Command::new(env::current_exe()?)
        .args([
            "--exact",
            "faults::worker",
            "--test-threads=1",
            "--nocapture",
        ])
        .env(
            "NEXT_FORGE_TEST_CHILD",
            json!({"request":q,"point":site}).to_string(),
        )
        .creation_flags(0x08000000)
        .output()?;
    ensure!(
        child.status.code() == Some(86),
        "{} {:?} {} {}",
        site,
        child.status,
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
    Ok(())
}
fn create() -> Result<Work> {
    let v = apply(&json!({"cmd":"new","op":id(),"mode":"lab","prompt":id(),"held":true}))?;
    load(&db()?, text(&v, "id"))
}
fn project() -> Result<Value> {
    let p = root().parent().unwrap().join("project");
    fs::create_dir(&p)?;
    fs::write(p.join("a.txt"), "before")?;
    fs::write(p.join("b.txt"), "keep")?;
    fs::write(p.join("d.txt"), "remove")?;
    let v = apply(
        &json!({"cmd":"new","op":id(),"mode":"copy","project":p,"confirm":true,"prompt":"isolated offline test","held":true}),
    )?;
    let mut w = load(&db()?, text(&v, "id"))?;
    workspace::prepare(&w)?;
    let copy = PathBuf::from(&w.path);
    fs::write(copy.join("a.txt"), "after")?;
    fs::write(copy.join("c.txt"), "added")?;
    fs::remove_file(copy.join("d.txt"))?;
    let measure = workspace::measure(&w)?;
    w.digest = text(&measure, "digest").to_string();
    w.status = "done".into();
    tx(|c| {
        record(c, &w, "files.measured", measure)?;
        save(c, &mut w)
    })?;
    let view = call(&json!({"cmd":"compare","id":w.id,"rev":1}))?;
    w.merge_token = text(&view, "token").to_string();
    w.status = "publishing".into();
    save(&db()?, &mut w)?;
    engine::run(&w)?;
    let seq: i64 = db()?.query_row(
        "SELECT seq FROM events WHERE work=? AND kind='release.combined'",
        [&w.id],
        |r| r.get(0),
    )?;
    let pre = call(&json!({"cmd":"deploy_preview","mode":"apply","id":w.id,"rev":1,"seq":seq}))?;
    Ok(
        json!({"cmd":"deploy","id":w.id,"mode":"apply","seq":seq,"rev":1,"token":pre["token"],"confirm":true}),
    )
}
fn check_project(req: &Value, site: &str, rollback: bool) -> Result<()> {
    let mut q = req.clone();
    q["op"] = json!(id());
    if rollback {
        let receipt = call(&q)?;
        ensure!(
            receipt["state"] == "applied",
            "apply before rollback failed {receipt}"
        );
        let mut back = json!({"cmd":"deploy_preview","mode":"rollback","id":q["id"],"rev":1,"deployment":receipt["deployment"]});
        let view = call(&back)?;
        back["cmd"] = json!("deploy");
        back["token"] = view["token"].clone();
        back["op"] = json!(id());
        back["confirm"] = json!(true);
        q = back;
    }
    interrupt(&q, site)?;
    let receipt = call(&json!({"cmd":"receipt","op":q["op"]}))?;
    ensure!(call(&q)? == receipt, "receipt changed during replay");
    let mode = if site == "returned" {
        "rollback"
    } else {
        "recover"
    };
    let mut undo = json!({"cmd":"deploy_preview","mode":mode,"id":q["id"],"rev":1,"deployment":receipt["deployment"]});
    let view = call(&undo)?;
    undo["token"] = view["token"].clone();
    undo["cmd"] = json!("deploy");
    undo["confirm"] = json!(true);
    undo["op"] = json!(id());
    let r = call(&undo)?;
    ensure!(
        r["state"] == "restored" && r == call(&undo)?,
        "restore failed {r}"
    );
    let p = root().parent().unwrap().join("project");
    ensure!(
        fs::read(p.join("a.txt"))? == b"before"
            && fs::read(p.join("b.txt"))? == b"keep"
            && fs::read(p.join("d.txt"))? == b"remove"
            && !p.join("c.txt").exists()
            && fs::read_dir(p)?.count() == 3,
        "tree changed"
    );
    Ok(())
}
fn check_control(site: &str) -> Result<()> {
    let mut w = create()?;
    w.instance = id();
    w.turn = id();
    w.thread = id();
    w.status = "running".into();
    w.sent = true;
    save(&db()?, &mut w)?;
    let op = id();
    let input = id();
    let issued =
        apply(&json!({"cmd":"steer","op":op,"rev":1,"turn":w.turn,"id":w.id,"prompt":input}))?;
    ensure!(
        !report::claim_control(&w, &op, "wrong")?,
        "changed input was sent"
    );
    interrupt(
        &json!({"cmd":"claim","op":op,"id":w.id,"value":input}),
        site,
    )?;
    engine::break_run(&w, "abrupt test")?;
    let receipt = call(&json!({"cmd":"receipt","op":op}))?;
    let state: String = db()?.query_row(
        "SELECT state FROM commands WHERE op=? AND work=? AND turn=?",
        params![op, w.id, w.turn],
        |r| r.get(0),
    )?;
    ensure!(
        state
            == if matches!(site, "committed" | "external_effect") {
                "unknown"
            } else {
                "expired"
            },
        "unexpected state {state}"
    );
    ensure!(
        receipt == issued
            && !report::claim_control(&w, &op, &input)?
            && load(&db()?, &w.id)?.status == "unknown",
        "unconfirmed control resent"
    );
    let sink = root().join(&op);
    ensure!(
        sink.exists() == (site == "external_effect"),
        "external effect mismatch"
    );
    if site == "external_effect" {
        ensure!(fs::read_to_string(sink)? == input, "wrong effect");
    }
    Ok(())
}
fn check_submit(follow: bool, site: &str) -> Result<()> {
    let op = id();
    let prompt = id();
    let mut q = json!({"cmd":"new","mode":"lab","held":true,"op":op,"prompt":prompt});
    if follow {
        let w = create()?;
        apply(&json!({"cmd":"cancel","op":id(),"id":w.id,"rev":1}))?;
        q = json!({"cmd":"follow","held":true,"op":op,"prompt":prompt,"id":w.id,"rev":1});
    }
    interrupt(&q, site)?;
    let receipt = call(&json!({"cmd":"receipt","op":op}));
    ensure!(
        receipt.is_ok() == matches!(site, "committed" | "returned"),
        "uncertain commit"
    );
    let ack = apply(&q)?;
    if let Ok(r) = receipt {
        ensure!(ack == r, "ack lost");
    }
    ensure!(ack == apply(&q)?, "repeated receipt changed");
    let w = load(&db()?, text(&ack, "id"))?;
    ensure!(
        w.prompt == prompt && w.rev == if follow { 2 } else { 1 } && (!follow || q["id"] == w.id),
        "wrong target"
    );
    q["prompt"] = json!(id());
    ensure!(apply(&q).is_err(), "changed payload accepted");
    let total:i64=db()?.query_row("SELECT count(*) FROM events WHERE work=? AND rev=? AND kind IN ('work.created','work.follow')",params![w.id,w.rev],|r|r.get(0))?;
    ensure!(
        total == 1 && w.status == "queued" && w.schedule.held,
        "duplicate acceptance"
    );
    Ok(())
}
#[test]
fn campaign() -> Result<()> {
    let Ok(spec) = env::var("NEXT_FORGE_TEST_CAMPAIGN") else {
        return Ok(());
    };
    isolated()?;
    let config: Value = serde_json::from_str(&spec)?;
    let count = config["count"].as_u64().unwrap();
    let mut seed = config["seed"].as_u64().unwrap();
    let mut random = |size: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % size
    };
    crate::init()?;
    let decoy = create()?;
    let project = project()?;
    let mut results = BTreeMap::new();
    let mut latency = Vec::new();
    let start = Instant::now();
    for index in 0..count {
        let i = random(10);
        let (kind, sites): (&str, &[&str]) = match i {
            0 | 1 => (
                if i == 0 { "deploy" } else { "rollback" },
                &[
                    "intent_durable",
                    "stage_created",
                    "stage_partial",
                    "file_staged",
                    "old_moved",
                    "file_placed",
                    "files_durable",
                    "returned",
                ],
            ),
            2..=3 => (
                "claim",
                &[
                    "tx_open",
                    "event_inserted",
                    "before_commit",
                    "committed",
                    "external_effect",
                ],
            ),
            _ => (
                if i < 7 { "new" } else { "follow" },
                &[
                    "tx_open",
                    "event_inserted",
                    "work_saved",
                    "receipt_inserted",
                    "before_commit",
                    "committed",
                    "returned",
                ],
            ),
        };
        let len = sites.len() - usize::from(kind == "rollback");
        let site = sites[random(len as u64) as usize];
        match kind {
            "deploy" | "rollback" => check_project(&project, site, kind == "rollback")?,
            "claim" => check_control(site)?,
            _ => check_submit(kind == "follow", site)?,
        }
        let t = Instant::now();
        let pinned = load(&db()?, &decoy.id)?;
        ensure!(
            pinned.rev == 1
                && pinned.updated == decoy.updated
                && pinned.prompt == decoy.prompt
                && pinned.status == "queued",
            "cross work mutation"
        );
        latency.push(t.elapsed().as_micros());
        *results.entry(format!("{kind}/{site}")).or_insert(0u64) += 1;
        if (index + 1) % 100 == 0 {
            println!("verified {} in {:?}", index + 1, start.elapsed());
        }
    }
    let integrity: String = db()?.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    ensure!(integrity == "ok", "{integrity}");
    latency.sort();
    let result = json!({"sites":results,"cases":count,"elapsedMs":start.elapsed().as_millis(),"integrity":integrity,"decoyReadP99Us":latency[latency.len()*99/100]});
    fs::write(
        root().join("result.json"),
        serde_json::to_vec_pretty(&result)?,
    )?;
    Ok(())
}
