use crate::*;
use anyhow::{Context, bail};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Work {
    pub id: String,
    pub title: String,
    pub mode: String,
    pub model: String,
    pub profile: String,
    pub project: String,
    pub path: String,
    pub goal: String,
    pub prompt: String,
    pub plan: String,
    pub status: String,
    pub thread: String,
    pub turn: String,
    pub previous: String,
    pub rev: u64,
    pub created: i64,
    pub updated: i64,
    pub reply: String,
    pub error: String,
    pub digest: String,
    pub parent: String,
    pub published: String,
    pub instance: String,
    pub decision: u64,
    pub review_epoch: u64,
    pub sent: bool,
    pub schedule: dispatch::Policy,
    pub guard: guard::Rules,
    #[serde(rename = "changeScope", skip_serializing_if = "Option::is_none")]
    pub change_scope: Option<scope::Scope>,
    #[serde(rename = "releaseRules", skip_serializing_if = "Option::is_none")]
    pub release_rules: Option<clearance::Rules>,
    pub candidate_seq: i64,
    pub approval_seq: i64,
    pub references: Vec<String>,
    pub merge_token: String,
    pub evidence_token: String,
    pub resolutions: std::collections::BTreeMap<String, String>,
    pub run_ms: i64,
    pub home: String,
}
impl Work {
    pub fn review_token(&self) -> String {
        hash(json!([self.id, self.turn, self.status, basis(self)]).to_string())
    }
    pub fn dir(&self) -> PathBuf {
        root().join("work").join(&self.id)
    }
    pub fn writable(&self) -> bool {
        self.mode != "read"
    }
    pub fn brief(&self) -> Value {
        json!({"id":self.id,"title":self.title,"mode":self.mode,"status":self.status,
        "rev":self.rev,"updated":self.updated,"parent":self.parent,"project":self.project})
    }
}
pub fn db() -> Result<Connection> {
    let c = Connection::open(root().join("forge.db"))?;
    // Keep retries short during bursts from independent CLI processes. SQLite's
    // default increasing sleep can miss many successive sub-ms WAL write slots.
    c.busy_handler(Some(|tries| {
        if tries >= 1620 {
            return false;
        }
        let micros = match tries {
            0..=7 => 500,
            8..=23 => 1000,
            _ => 5000,
        };
        std::thread::sleep(Duration::from_micros(micros));
        true
    }))?;
    c.execute_batch("PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;")?;
    Ok(c)
}
pub fn init() -> Result<()> {
    let c = db()?;
    c.execute_batch("PRAGMA journal_mode=WAL;
    CREATE TABLE IF NOT EXISTS works(id TEXT PRIMARY KEY,status TEXT,updated INTEGER,body TEXT);
    CREATE TABLE IF NOT EXISTS release_contracts(work TEXT PRIMARY KEY,policy TEXT NOT NULL);
    CREATE TRIGGER IF NOT EXISTS require_contract BEFORE INSERT ON works
    WHEN EXISTS(SELECT 1 FROM release_contracts WHERE work=NEW.id) AND json_type(NEW.body,'$.releaseRules') IS NOT 'object'
    BEGIN SELECT RAISE(ABORT,'release contract missing: use the matching host'); END;
    CREATE TABLE IF NOT EXISTS dispatch_counter (id INTEGER PRIMARY KEY CHECK(id=1),ticket INTEGER NOT NULL);
    CREATE INDEX IF NOT EXISTS by_status ON works(status,updated);
    CREATE TABLE IF NOT EXISTS ops(id TEXT PRIMARY KEY,signature TEXT,body TEXT);
    CREATE TABLE IF NOT EXISTS events(seq INTEGER PRIMARY KEY AUTOINCREMENT,work TEXT,rev INTEGER,at INTEGER,kind TEXT,body TEXT);
    CREATE INDEX IF NOT EXISTS feed ON events(work,seq);
    CREATE TABLE IF NOT EXISTS output_blocks(seq INTEGER PRIMARY KEY REFERENCES events(seq) ON DELETE CASCADE, data BLOB NOT NULL);
    CREATE INDEX IF NOT EXISTS pulse ON events(seq) WHERE kind NOT IN ('item/commandExecution/outputDelta','item/agentMessage/delta','item/plan/delta','files.activity','turn/diff/updated');
    CREATE INDEX IF NOT EXISTS by_kind ON events(work,rev,kind,seq);
    CREATE TABLE IF NOT EXISTS core_feed(instance TEXT NOT NULL,n INTEGER NOT NULL,checksum TEXT NOT NULL,event INTEGER UNIQUE REFERENCES events(seq),PRIMARY KEY(instance,n)) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS settings(id INTEGER PRIMARY KEY,paused INTEGER);
    INSERT OR IGNORE INTO settings VALUES(1,0);
    CREATE TABLE IF NOT EXISTS deployments(id TEXT PRIMARY KEY,work TEXT,rev INTEGER,project TEXT,status TEXT,entry TEXT);
    CREATE INDEX IF NOT EXISTS deployments_by_project ON deployments(project,status);
    CREATE TABLE IF NOT EXISTS tool_grants(work TEXT,rev INTEGER,instance TEXT,span INTEGER,sha TEXT,state TEXT,expires INTEGER,info TEXT,preview TEXT,PRIMARY KEY(instance,span));
    CREATE INDEX IF NOT EXISTS tool_inbox ON tool_grants(state,work);
    CREATE TABLE IF NOT EXISTS commands(n INTEGER PRIMARY KEY AUTOINCREMENT,op TEXT UNIQUE,work TEXT,rev INTEGER,turn TEXT,kind TEXT,value TEXT,state TEXT);
    CREATE TABLE IF NOT EXISTS document_commands(op TEXT PRIMARY KEY,note TEXT,basis TEXT);
    CREATE INDEX IF NOT EXISTS controls ON commands(work,rev,state,n);
    CREATE TABLE IF NOT EXISTS review_observations(note TEXT PRIMARY KEY,work TEXT NOT NULL,token TEXT NOT NULL,evidence TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS review_basis(note TEXT PRIMARY KEY,basis TEXT);
    CREATE TABLE IF NOT EXISTS notes(id TEXT PRIMARY KEY,work TEXT,rev INTEGER,decision INTEGER,path TEXT,digest TEXT,state TEXT,source TEXT);
    CREATE INDEX IF NOT EXISTS by_work_note ON notes(work);
    CREATE INDEX IF NOT EXISTS by_inbox ON notes(state,work,rev);
    CREATE INDEX IF NOT EXISTS by_document ON document_commands(note);
    ")?;
    Ok(())
}
// Share the local writer turn with the delivery batcher. SQLite still arbitrates
// between processes. No time spent opening a connection counts against this lock.
pub(crate) fn write_turn() -> std::sync::MutexGuard<'static, ()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    TURN.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
pub fn tx<T>(f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
    tx_on(&mut db()?, f)
}
fn tx_on<T>(c: &mut Connection, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
    let _turn = write_turn();
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    #[cfg(test)]
    crate::faults::point("tx_open");
    let v = f(&t)?;
    #[cfg(test)]
    crate::faults::point("before_commit");
    t.commit()?;
    #[cfg(test)]
    crate::faults::point("committed");
    Ok(v)
}
pub fn load(c: &Connection, id: &str) -> Result<Work> {
    let s: String = c
        .query_row("SELECT body FROM works WHERE id=?", [id], |r| r.get(0))
        .context("工作不存在")?;
    Ok(serde_json::from_str(&s)?)
}
pub fn save(c: &Connection, w: &mut Work) -> Result<()> {
    w.updated = now();
    c.execute(
        "INSERT OR REPLACE INTO works VALUES(?,?,?,?)",
        params![w.id, w.status, w.updated, serde_json::to_string(w)?],
    )?;
    #[cfg(test)]
    crate::faults::point("work_saved");
    Ok(())
}
pub fn record(c: &Connection, w: &Work, kind: &str, v: Value) -> Result<()> {
    c.execute(
        "INSERT INTO events(work,rev,at,kind,body) VALUES(?,?,?,?,?)",
        params![w.id, w.rev, now(), kind, v.to_string()],
    )?;
    #[cfg(test)]
    crate::faults::point("event_inserted");
    Ok(())
}
pub fn edit<T>(
    id: &str,
    rev: u64,
    f: impl FnOnce(&Connection, &mut Work) -> Result<T>,
) -> Result<T> {
    tx(|c| {
        let mut w = load(c, id)?;
        ensure!(w.rev == rev, "轮次已变更");
        let v = f(c, &mut w)?;
        save(c, &mut w)?;
        Ok(v)
    })
}
pub fn paused(c: &Connection) -> Result<bool> {
    Ok(c.query_row("SELECT paused FROM settings", [], |r| r.get(0))?)
}
pub fn all(c: &Connection) -> Result<Vec<Work>> {
    let mut st = c.prepare("SELECT body FROM works ORDER BY updated DESC")?;
    let rows = st.query_map([], |r| r.get::<_, String>(0))?;
    rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
}
pub fn query(q: &Value) -> Result<Value> {
    let mut conn = db()?;
    let c = &conn.transaction()?;
    let id = text(q, "id");
    match text(q, "cmd") {
        "inspect_change" => workspace::preview::inspect(c, q),
        "release_review" => clearance::review(c, q),
        "compare" => workspace::merge::compare(c, q),
        "verify" => workspace::merge::verify(c, q),
        "deployments" => workspace::deploy::list(c, id),
        "pending" => Ok(json!(guard::pending(c, Some(id))?)),
        "pulse" => delivery_stream::pulse(c, q),
        "board" => dispatch::board(c),
        "acceptance" => report::acceptance(c, q),
        "briefing" => report::briefing(c, q),
        "control" => report::control(c, q),
        "controls" => report::controls(c, q),
        "state" => {
            let cursor: i64 =
                c.query_row("SELECT coalesce(max(seq),0) FROM events", [], |r| r.get(0))?;
            let list = if q["known"].as_i64() == Some(cursor) {
                vec![]
            } else {
                all(c)?.iter().map(Work::brief).collect::<Vec<_>>()
            };
            Ok(json!({"works":list,"paused":paused(c)?,"cursor":cursor,"time":now()}))
        }
        "get" => {
            let w = load(c, id)?;
            let mut result = serde_json::to_value(&w)?;
            result["reviewToken"] = json!(w.review_token());
            Ok(result)
        }
        "receipt" => {
            let body: String = c
                .query_row("SELECT body FROM ops WHERE id=?", [text(q, "op")], |r| {
                    r.get(0)
                })
                .context("尚无本地收据")?;
            Ok(serde_json::from_str(&body)?)
        }
        "evidence" => {
            let seq = q["seq"].as_i64().context("缺少证据编号")?;
            let body: String = c
                .query_row(
                    "SELECT body FROM events WHERE work=? AND seq=?",
                    params![id, seq],
                    |r| r.get(0),
                )
                .context("证据不存在")?;
            let mut v = serde_json::from_str(&body)?;
            delivery_stream::expand(c, seq, &mut v)?;
            Ok(v)
        }
        "events" => {
            let after = q["after"].as_i64().unwrap_or(0);
            let track = q["track"] == true && q["compact"] == true;
            let limit = q["limit"]
                .as_i64()
                .unwrap_or(120)
                .clamp(1, if track { 4096 } else { 300 });
            let mut stmt=c.prepare(if track{
                "SELECT seq,rev,at,kind,CASE WHEN kind='item/commandExecution/outputDelta' THEN json_object('preview',substr(json_extract(body,'$.payload.delta'),1,96)) ELSE body END FROM events WHERE work=? AND seq>? ORDER BY seq LIMIT ?"
            }else{"SELECT seq,rev,at,kind,body FROM events WHERE work=? AND seq>? ORDER BY seq LIMIT ?"})?;
            let mut rows = stmt.query(params![id, after, limit + 1])?;
            let mut more = false;
            let mut out = vec![];
            let mut cursor = after;
            let mut bytes = 0;
            while let Some(row) = rows.next()? {
                let s: String = row.get(4)?;
                let seq: i64 = row.get(0)?;
                let mut data: Value = serde_json::from_str(&s)?;
                if q["compact"] != true {
                    bytes += data["outputBlock"]["bytes"].as_u64().unwrap_or(0) as usize;
                }
                bytes += s.len();
                if (bytes > 1024 * 1024 && !out.is_empty()) || out.len() >= limit as usize {
                    more = true;
                    break;
                }
                cursor = seq;
                if q["compact"] != true {
                    delivery_stream::expand_or_flag(c, seq, &mut data);
                }
                if q["compact"] == true
                    && data["outputBlock"].is_null()
                    && s.len() > 512
                    && !row.get::<_, String>(3)?.starts_with("core.")
                {
                    let p = &data["payload"];
                    data = json!({"payload":{"type":p["type"],"id":p["id"],"delta":clip(text(p,"delta"),480)},"preview":clip(&s,200)});
                }
                out.push(json!({"seq":cursor,"rev":row.get::<_,i64>(1)?,"at":row.get::<_,i64>(2)?,"kind":row.get::<_,String>(3)?,"data":data}));
            }
            Ok(json!({"events":out,"cursor":cursor,"more":more}))
        }
        "observation" => observation::packet(c, &load(c, id)?),
        "notes" => {
            let mut stmt=c.prepare("SELECT id,rev,decision,path,digest,state,source,(SELECT basis FROM review_basis WHERE note=notes.id) FROM notes WHERE work=? ORDER BY rowid DESC")?;
            let mut rows = stmt.query([id])?;
            let mut out = vec![];
            let w = load(c, id)?;
            let current = basis(&w);
            let mut packet = None;
            while let Some(row) = rows.next()? {
                let path: String = row.get(3)?;
                let digest: String = row.get(4)?;
                let body = fs::read_to_string(&path).unwrap_or_default();
                let valid = hash(body.as_bytes()) == digest;
                let pin = observation::binding(c, &w, &row.get::<_, String>(0)?)?;
                let mut valid_basis = row.get::<_, Option<String>>(7)?.as_ref() == Some(&current);
                if let Some((token, _)) = &pin {
                    if packet.is_none() {
                        packet = Some(observation::packet(c, &w)?);
                    }
                    valid_basis &= packet.as_ref().is_some_and(|p| p["reviewToken"] == *token);
                }
                out.push(json!({"current":valid_basis,"observation":pin.map(|(_,v)|v),"note":row.get::<_,String>(0)?,"rev":row.get::<_,u64>(1)?,"decision":row.get::<_,u64>(2)?,"path":path,"digest":digest,"valid":valid,"source":row.get::<_,String>(6)?,"state":row.get::<_,String>(5)?,"delivery":report::delivery(c,&row.get::<_,String>(0)?)?,"body":if valid {clip(&body,3000)}else{"原件缺失或已变化".to_string()}}));
            }
            Ok(json!(out))
        }
        "changes" => {
            let w = load(c, id)?;
            let rev = q["rev"].as_u64().unwrap_or(w.rev);
            ensure!(rev > 0 && rev <= w.rev, "轮次不存在");
            if q["scope"] == "round" {
                let digest:Option<String>=c.query_row("SELECT json_extract(body,'$.round.manifest') FROM events WHERE work=? AND rev=? AND kind='files.measured' ORDER BY seq DESC LIMIT 1",params![w.id,rev],|r|r.get(0)).optional()?.flatten();
                let Some(digest) = digest else {
                    return Ok(Value::Null);
                };
                let bytes = fs::read(w.dir().join(format!("round-{rev}.json")))?;
                ensure!(hash(&bytes) == digest, "本轮清单摘要不匹配");
                return Ok(serde_json::from_slice(&bytes)?);
            }
            let p = w.dir().join(format!("changes-{rev}.json"));
            Ok(if p.exists() {
                let bytes = fs::read(p)?;
                let expected:Option<String>=c.query_row("SELECT json_extract(body,'$.changesManifest') FROM events WHERE work=? AND rev=? AND kind='files.measured' ORDER BY seq DESC LIMIT 1",params![w.id,rev],|r|r.get(0)).optional()?.flatten();
                if let Some(h) = expected {
                    ensure!(hash(&bytes) == h, "累计清单摘要不匹配");
                }
                serde_json::from_slice(&bytes)?
            } else {
                json!([])
            })
        }
        _ => bail!("未知查询"),
    }
}
fn checked_text(q: &Value, k: &str, max: usize) -> Result<String> {
    let s = text(q, k).trim();
    ensure!(
        !s.is_empty() && s.len() <= max,
        "{k} 不能为空且不能超过 {max} 字节"
    );
    Ok(s.to_owned())
}
pub(crate) fn basis(w: &Work) -> String {
    // Existing open reviews retain their basis until the next evidence change.
    if w.review_epoch > 0 {
        return hash(
            json!([
                w.id,
                w.rev,
                w.decision,
                w.review_epoch,
                hash(&w.plan),
                w.digest
            ])
            .to_string(),
        );
    }
    hash(format!(
        "{}:{}:{}:{}",
        w.rev,
        w.decision,
        hash(&w.plan),
        w.digest
    ))
}
fn queue(c: &Connection, w: &mut Work, op: &str, kind: &str, value: &str) -> Result<()> {
    ensure!(
        w.status == "running" || (kind == "cancel" && w.status == "starting"),
        "当前任务不能执行此操作"
    );
    if kind == "steer" {
        ensure!(!w.turn.is_empty(), "还没有活动轮次");
    }
    {
        let cancelled: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM commands WHERE work=? AND rev=? AND kind='cancel')",
            params![w.id, w.rev],
            |r| r.get(0),
        )?;
        ensure!(!cancelled, "本轮已请求中断");
    }
    w.review_epoch = w.review_epoch.saturating_add(1);
    c.execute(
        "INSERT INTO commands(op,work,rev,turn,kind,value,state) VALUES(?,?,?,?,?,?,'pending')",
        params![op, w.id, w.rev, w.turn, kind, value],
    )?;
    record(
        c,
        w,
        "control.queued",
        json!({"op":op,"kind":kind,"target":w.turn}),
    )
}
pub fn apply(q: &Value) -> Result<Value> {
    let cmd = text(q, "cmd");
    let op = checked_text(q, "op", 100)?;
    let signature = hash(q.to_string());
    let mut conn = db()?;
    let previous = |c: &Connection| -> Result<Option<Value>> {
        if let Some((sig, body)) = c
            .query_row("SELECT signature,body FROM ops WHERE id=?", [&op], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .optional()?
        {
            ensure!(sig == signature, "同一操作号不能用于不同参数");
            return Ok(Some(serde_json::from_str(&body)?));
        }
        Ok(None)
    };
    // Existing operations are immutable for this API. Re-check a miss inside
    // the write transaction so concurrent submissions cannot both take effect.
    if let Some(v) = previous(&conn)? {
        return Ok(v);
    }
    let checked = if cmd == "approve_release" {
        Some(query(
            &json!({"cmd":"release_review","id":q["id"],"rev":q["rev"],"seq":q["seq"]}),
        )?)
    } else {
        None
    };
    tx_on(&mut conn, |c| {
        if let Some(v) = previous(c)? {
            return Ok(v);
        }
        let mut result = json!({"op":op,"cmd":cmd,"at":now()});
        if matches!(cmd, "pause" | "resume") {
            c.execute("UPDATE settings SET paused=?", [cmd == "pause"])?;
            result["paused"] = json!(paused(c)?);
        } else {
            let mut observed = None;
            let mut w = if cmd == "new" {
                let mode = checked_text(q, "mode", 10)?;
                ensure!(matches!(&*mode, "lab" | "read" | "copy"), "无效通道");
                let project = if mode == "lab" {
                    "本地演练".into()
                } else {
                    ensure!(q["confirm"] == true, "需明确授权使用本机 Codex");
                    workspace::source(text(q, "project"))?
                };
                let goal = checked_text(q, "prompt", 65536)?;
                let parent = text(q, "parent").to_owned();
                if !parent.is_empty() {
                    let _ = load(c, &parent)?;
                }
                let profile = text(q, "profile").to_owned();
                ensure!(profile.len() <= 128 * 1024, "方案过长");
                let id = id();
                let path = if mode == "read" {
                    project.clone()
                } else {
                    root()
                        .join("work")
                        .join(&id)
                        .join("project")
                        .display()
                        .to_string()
                };
                let model = if mode == "lab" {
                    "gpt-6.1-terra".to_string()
                } else {
                    text(q, "model").trim().to_string()
                };
                ensure!(model.len() < 180, "模型名过长");
                Work {
                    id,
                    title: goal.lines().next().unwrap().chars().take(54).collect(),
                    mode,
                    model,
                    profile,
                    goal: goal.clone(),
                    prompt: goal,
                    parent,
                    path,
                    project,
                    status: "queued".into(),
                    rev: 1,
                    created: now(),
                    home: local_home().display().to_string(),
                    ..Work::default()
                }
            } else {
                let w = load(c, text(q, "id"))?;
                ensure!(q["rev"].as_u64() == Some(w.rev), "目标轮次已改变，请刷新");
                if cmd == "note" && q["observed"] == true {
                    let packet = observation::packet(c, &w)?;
                    ensure!(
                        packet["reviewToken"] == q["reviewToken"],
                        "观察依据已变化，请重新读取"
                    );
                    observed = Some(packet);
                } else if let Some(token) = q.get("reviewToken") {
                    ensure!(
                        *token == w.review_token(),
                        "工作内容或状态已变，请重新核对草稿"
                    );
                }
                w
            };
            if cmd == "new" {
                w.release_rules = clearance::Rules::parse(q)?;
                clearance::bind(c, &w)?;
                w.change_scope = scope::Scope::from_request(q)?;
                ensure!(
                    w.writable() || w.change_scope.is_none(),
                    "只读工作不支持设定写入范围"
                );
                w.guard.configure(q)?;
                dispatch::configure(c, &mut w, q, true)?;
            } else {
                ensure!(
                    q.get("changeScope").is_none() && q.get("releaseRules").is_none(),
                    "范围和验收规则已固定，请新建独立工作"
                );
            }
            match cmd {
                "grant" => guard::decide(c, &w, q, &op)?,
                "schedule" => dispatch::configure(c, &mut w, q, false)?,
                "new" => record(
                    c,
                    &w,
                    "work.created",
                    json!({"mode":w.mode,"goal":w.goal,"parent":w.parent,"profileDigest":hash(&w.profile),"changeScope":w.change_scope,"releaseRules":w.release_rules}),
                )?,
                "follow" => {
                    let busy:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM deployments WHERE work=? AND status IN ('executing','interrupted'))",[&w.id],|r|r.get(0))?;
                    ensure!(!busy, "本项生效操作尚未核对，请先恢复");
                    ensure!(
                        matches!(
                            &*w.status,
                            "done" | "stopped" | "released" | "review" | "failed"
                        ),
                        "请等待结束，结果未知请先核查"
                    );
                    ensure!(w.mode == "lab" || q["confirm"] == true, "需确认真实执行");
                    w.prompt = checked_text(q, "prompt", 65536)?;
                    w.references = if let Some(notes) = q.get("includeNotes") {
                        serde_json::from_value(notes.clone())?
                    } else {
                        Vec::new()
                    };
                    ensure!(w.references.len() <= 16, "一次最多附带 16 份已采纳复审");
                    let _ = report::documents(c, &w)?;
                    w.rev += 1;
                    if !w.turn.is_empty() {
                        w.previous = std::mem::take(&mut w.turn);
                    }
                    w.reply.clear();
                    w.error.clear();
                    w.plan.clear();
                    w.sent = false;
                    w.digest.clear();
                    w.published.clear();
                    w.candidate_seq = 0;
                    w.approval_seq = 0;
                    w.evidence_token.clear();
                    w.merge_token.clear();
                    w.resolutions.clear();
                    w.status = "queued".into();
                    w.instance.clear();
                    w.run_ms = 0;
                    w.guard.configure(q)?;
                    dispatch::configure(c, &mut w, q, true)?;
                    record(
                        c,
                        &w,
                        "work.follow",
                        json!({"previous":w.previous,"input":w.prompt,"references":w.references}),
                    )?;
                }
                "cancel" => {
                    if let Some(turn) = q.get("turn") {
                        ensure!(turn.as_str() == Some(w.turn.as_str()), "中断目标轮次不匹配");
                    }
                    if w.status == "queued" {
                        w.status = "stopped".into();
                        record(c, &w, "control.cancelled", json!({"beforeStart":true}))?;
                    } else {
                        queue(c, &mut w, &op, "cancel", "")?;
                    }
                }
                "steer" => {
                    ensure!(text(q, "turn") == w.turn, "活动轮次不匹配");
                    queue(c, &mut w, &op, "steer", &checked_text(q, "prompt", 65536)?)?;
                }
                "resolve" => {
                    ensure!(w.status == "unknown", "只有结果未知时需要核查");
                    ensure!(q["confirmed"] == true, "需要明确核查结果");
                    let note = checked_text(q, "reason", 4096)?;
                    record(c, &w, "work.checked", json!({"reason":note,"old":w.error}))?;
                    w.status = "stopped".into();
                    w.error.clear();
                }
                "note" => {
                    ensure!(
                        q["decision"].as_u64() == Some(w.decision),
                        "依据的决定已经变化"
                    );
                    let body = checked_text(q, "body", 512 * 1024)?;
                    let n = id();
                    let dir = w.dir().join("inbox");
                    fs::create_dir_all(&dir)?;
                    let path = dir.join(format!("{n}.md"));
                    fs::write(&path, &body)?;
                    let digest = hash(&body);
                    ensure!(hash(fs::read(&path)?) == digest, "文档校验失败");
                    let source = clip(text(q, "source"), 120);
                    if let Some(ref packet) = observed {
                        observation::attach(c, &w, &n, packet)?;
                    }
                    c.execute(
                        "INSERT INTO notes VALUES(?,?,?,?,?,?,'open',?)",
                        params![
                            n,
                            w.id,
                            w.rev,
                            w.decision,
                            path.display().to_string(),
                            digest,
                            source
                        ],
                    )?;
                    c.execute(
                        "INSERT INTO review_basis VALUES(?,?)",
                        params![n, basis(&w)],
                    )?;
                    record(
                        c,
                        &w,
                        "advice.received",
                        json!({"source":source,"path":path,"digest":digest,"note":n}),
                    )?;
                    if w.release_rules.is_some() && w.status == "released" {
                        clearance::revoke(c, &mut w, "new_review")?;
                    }
                    result["path"] = json!(path);
                    result["note"] = json!(n);
                }
                "decide" => {
                    let n = text(q, "note");
                    let (r,d,p,h):(u64,u64,String,String)=c.query_row("SELECT rev,decision,path,digest FROM notes WHERE work=? AND id=? AND state='open'",params![w.id,n],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
                    let choice = text(q, "choice");
                    ensure!(matches!(choice, "adopt" | "dismiss"), "请选择采纳或搁置");
                    ensure!(
                        choice == "adopt" || q.get("blockSpan").is_none(),
                        "搁置意见不能拒绝工具"
                    );
                    if choice == "adopt" {
                        let expected: String = c
                            .query_row("SELECT basis FROM review_basis WHERE note=?", [n], |r| {
                                r.get(0)
                            })
                            .context("旧意见缺少版本依据，请重新评估")?;
                        ensure!(
                            basis(&w) == expected
                                && (w.rev, w.decision) == (r, d)
                                && hash(fs::read(&p)?) == h,
                            "计划、成果、轮次、决定或文档已变化，请重新评估"
                        );
                        observation::validate(c, &w, n, q, &op)?;
                        if q["deliver"] == true {
                            ensure!(text(q, "turn") == w.turn, "目标轮次已变更");
                            queue(
                                c,
                                &mut w,
                                &op,
                                "steer",
                                &format!(
                                    "主控已采纳复审意见。请读取此文档后继续，原授权范围不变。\n{p}"
                                ),
                            )?;
                        }
                        w.decision += 1;
                    }
                    if choice == "adopt" && q["deliver"] == true {
                        c.execute(
                            "INSERT INTO document_commands VALUES(?,?,?)",
                            params![op, n, basis(&w)],
                        )?;
                    }
                    c.execute("UPDATE notes SET state=? WHERE id=?", params![choice, n])?;
                    record(
                        c,
                        &w,
                        "advice.decided",
                        json!({"choice":choice,"note":n,"document":p,"decision":w.decision,"blockedSpan":q["blockSpan"],"delivering":choice=="adopt" && q["deliver"]==true,"op":op}),
                    )?;
                }
                "approve_release" => {
                    let approved = clearance::approve(
                        c,
                        &mut w,
                        q,
                        checked.as_ref().context("缺少已核查候选版本")?,
                    )?;
                    result["approval"] = json!(approved);
                }
                "withdraw_release" => {
                    ensure!(
                        q["approval"] == w.approval_seq && q["confirm"] == true,
                        "请确认当前验收编号"
                    );
                    clearance::revoke(c, &mut w, &checked_text(q, "reason", 2048)?)?;
                }
                "accept" | "combine" => {
                    clearance::check_contract(c, &w)?;
                    ensure!(
                        !w.release_rules.as_ref().is_some_and(|x| x.require_evidence)
                            || q["evidenceToken"].is_string(),
                        "本工作要求绑定交付证据，请先核验"
                    );
                    ensure!(
                        w.writable()
                            && w.status == "done"
                            && !w.digest.is_empty()
                            && text(q, "digest") == w.digest,
                        "当前版本不能交付"
                    );
                    w.merge_token.clear();
                    w.resolutions.clear();
                    w.evidence_token.clear();
                    if q.get("evidenceToken").is_some() {
                        let token = checked_text(q, "evidenceToken", 64)?;
                        ensure!(
                            token.len() == 64 && token.bytes().all(|c| c.is_ascii_hexdigit()),
                            "请提供有效的交付证据凭证"
                        );
                        w.evidence_token = token;
                    }
                    if cmd == "combine" {
                        ensure!(w.mode == "copy", "仅副本施工支持三方核对");
                        w.merge_token = checked_text(q, "token", 64)?;
                        ensure!(
                            w.merge_token.len() == 64
                                && w.merge_token.bytes().all(|b| b.is_ascii_hexdigit()),
                            "请先生成有效核对凭证"
                        );
                        w.resolutions = workspace::merge::choices(q)?;
                    }
                    w.status = "sealing".into();
                    record(
                        c,
                        &w,
                        "release.requested",
                        json!({"digest":w.digest,"token":w.merge_token,"resolutions":w.resolutions,"evidenceToken":w.evidence_token}),
                    )?;
                }
                _ => bail!("未知命令"),
            }
            result["id"] = json!(w.id);
            result["rev"] = json!(w.rev);
            result["status"] = json!(w.status);
            save(c, &mut w)?;
        }
        c.execute(
            "INSERT INTO ops VALUES(?,?,?)",
            params![op, signature, result.to_string()],
        )?;
        #[cfg(test)]
        crate::faults::point("receipt_inserted");
        Ok(result)
    })
}
