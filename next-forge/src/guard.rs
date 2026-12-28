//! Optional, per-launch supervisor. A permission authorizes exactly one immutable
//! dispatch. It never expands Codex's own sandbox, file policy or account limits.
use crate::{
    store::{self, Work},
    *,
};
use anyhow::bail;
use rusqlite::{Connection, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Default, Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Rules {
    pub review_all: bool,
    pub review_tools: Vec<String>,
    pub deny_tools: Vec<String>,
    pub max_tools: u64,
    pub generation_limit: u64,
}
impl Rules {
    fn tools(&self) -> bool {
        self.review_all
            || !self.review_tools.is_empty()
            || !self.deny_tools.is_empty()
            || self.max_tools > 0
    }
    pub fn configure(&mut self, q: &Value) -> Result<()> {
        if let Some(r) = q.get("guard") {
            *self = serde_json::from_value(r.clone())?;
            ensure!(
                self.review_tools.len() + self.deny_tools.len() <= 256
                    && self
                        .review_tools
                        .iter()
                        .chain(&self.deny_tools)
                        .all(|s| !s.is_empty() && forge_observer::ident(s) == *s),
                "工具策略名称或数量无效"
            );
        }
        Ok(())
    }
}
struct Link {
    active: Mutex<bool>,
    ready: AtomicBool,
    started: Instant,
}
impl Link {
    fn active(&self) -> bool {
        self.active.lock().is_ok_and(|active| *active)
    }
}
pub struct Guard {
    path: PathBuf,
    link: Arc<Link>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Drop for Guard {
    fn drop(&mut self) {
        if let Ok(mut active) = self.link.active.lock() {
            *active = false;
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        let _ = fs::remove_file(&self.path);
    }
}
impl Guard {
    pub fn ready(&self) -> bool {
        self.link.ready.load(Ordering::Acquire)
    }
}
pub fn start(cmd: &mut Command, w: &Work) -> Result<Option<Guard>> {
    cmd.env_remove("NEXT_FORGE_CONTROL");
    let tools = w.guard.tools() || w.change_scope.is_some();
    if !tools && w.guard.generation_limit == 0 {
        return Ok(None);
    }
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let token = format!("{}{}", id(), id());
    let path = monitor::path(w).with_extension("ticket");
    let mut file = fs::File::create_new(&path)?;
    serde_json::to_writer(
        &mut file,
        &json!({"port":listener.local_addr()?.port(),"nonce":token,
        "tools":tools,"generation_limit":w.guard.generation_limit}),
    )?;
    file.flush()?;
    drop(file);
    cmd.env("NEXT_FORGE_CONTROL", "1");
    let link = Arc::new(Link {
        active: Mutex::new(true),
        ready: AtomicBool::new(false),
        started: Instant::now(),
    });
    let state = link.clone();
    let run = w.clone();
    let worker = thread::Builder::new()
        .name("forge-supervisor".into())
        .spawn(move || {
            let result = serve(listener, &run, &token, &state);
            state.ready.store(false, Ordering::Release);
            if result.is_err() && state.active() {
                let _ = store::db().and_then(|c| {
                    store::record(&c, &run, "guard.closed", json!({"instance":run.instance}))
                });
            }
        })?;
    Ok(Some(Guard {
        path,
        link,
        worker: Some(worker),
    }))
}
fn serve(listener: TcpListener, w: &Work, token: &str, link: &Link) -> Result<()> {
    let mut io = loop {
        if !link.active() {
            return Ok(());
        }
        let (stream, _) = match listener.accept() {
            Ok(v) => v,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(1)))?;
        stream.set_nodelay(true)?;
        let mut io = BufReader::new(stream);
        let mut line = String::new();
        if io.by_ref().take(66).read_line(&mut line).is_ok()
            && line.strip_suffix('\n') == Some(token)
        {
            break io;
        }
    };
    drop(listener);
    io.get_mut()
        .set_read_timeout(Some(Duration::from_millis(250)))?;
    let mut db = store::db()?;
    store::record(
        &db,
        w,
        "guard.armed",
        json!({"instance":w.instance,"policy":w.guard}),
    )?;
    link.ready.store(true, Ordering::Release);
    let mut count = 0;
    let mut buf = vec![];
    while link.active() {
        match io
            .by_ref()
            .take(100000 - buf.len() as u64)
            .read_until(b'\n', &mut buf)
        {
            Ok(0) => break,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) =>
            {
                continue;
            }
            Err(e) => return Err(e.into()),
            _ => {}
        }
        ensure!(buf.last() == Some(&b'\n'), "控制记录超限");
        let request: Request = serde_json::from_slice(&buf)?;
        buf.clear();
        count += 1;
        // No reads during admission. Never wait for socket space under the database lock.
        let stream = io.get_mut();
        stream.set_nonblocking(true)?;
        admit(&mut db, stream, w, &request, count, link)?;
        stream.set_nonblocking(false)?;
    }
    Ok(())
}
fn answer(io: &mut impl Write, span: u64, allowed: bool) -> Result<()> {
    let mut response = [0u8; 9];
    response[..8].copy_from_slice(&span.to_be_bytes());
    response[8] = u8::from(allowed);
    // The permission bit is last. A short write must close the link, never retry a stale grant.
    ensure!(io.write(&response)? == response.len(), "控制响应不完整");
    Ok(())
}

fn sensitive_preview(input: &str) -> bool {
    fn hidden_string(value: &Value) -> bool {
        match value {
            Value::String(s) => clean(s) != *s,
            Value::Array(items) => items.iter().any(hidden_string),
            Value::Object(fields) => fields.values().any(hidden_string),
            _ => false,
        }
    }
    if clean(input) != input {
        return true;
    }
    // JSON tool arguments can hide quotes in a command or escape part of a key.
    // Only inspect the decoded form. The reviewer must see the exact hashed input.
    if input.contains('\\')
        && let Ok(value) = serde_json::from_str::<Value>(input)
    {
        let normalized = value.to_string();
        return clean(&normalized) != normalized || hidden_string(&value);
    }
    false
}

#[derive(Deserialize)]
struct Request {
    span: u64,
    thread: String,
    turn: String,
    call: String,
    tool: String,
    sha256: String,
    bytes: u64,
    preview: Option<String>,
}
impl Request {
    fn policy(&self, rules: &Rules, count: u64) -> (&'static str, &'static str) {
        if rules.max_tools > 0 && count > rules.max_tools {
            return ("deny", "limit");
        }
        if rules.deny_tools.contains(&self.tool) {
            return ("deny", "denied");
        }
        let review = rules.review_all || rules.review_tools.contains(&self.tool);
        // The core can send null when its preview boundary splits a UTF-8 character.
        if self.bytes > 12288 {
            if review || self.preview.as_ref().is_some_and(|s| s.len() != 12288) {
                return ("deny", "incomplete");
            }
        } else {
            let Some(s) = &self.preview else {
                return ("deny", "incomplete");
            };
            if self.bytes != s.len() as u64
                || hash(s) != self.sha256
                || (review && sensitive_preview(s))
            {
                return ("deny", "incomplete");
            }
        }
        if review {
            ("pending", "pending")
        } else {
            ("allow", "policy")
        }
    }

    fn register(&self, c: &Connection, w: &Work, count: u64, expires: i64) -> Result<&'static str> {
        let (mut initial, mut reason) = self.policy(&w.guard, count);
        let scope = w
            .change_scope
            .as_ref()
            .filter(|_| self.tool == "apply_patch")
            .map(|policy| {
                let check = if self.bytes > 12288
                    || self
                        .preview
                        .as_ref()
                        .is_none_or(|s| s.len() as u64 != self.bytes || hash(s) != self.sha256)
                {
                    policy.assess("")
                } else {
                    policy.assess(self.preview.as_deref().unwrap_or_default())
                };
                if check["state"] != "inside" && initial != "deny" {
                    initial = "deny";
                    reason = if check["state"] == "outside" {
                        "outside_scope"
                    } else {
                        "unverified_scope"
                    };
                }
                check
            });
        let preview = if initial == "pending" {
            self.preview.as_deref().unwrap_or_default()
        } else {
            ""
        };
        let info = json!({"tool":self.tool,"call":self.call,"instance":w.instance,"turn":self.turn,
            "span":self.span,"sha256":self.sha256,"reason":reason,"expires":expires,"number":count,"scope":scope});
        c.execute("INSERT INTO tool_grants(work,rev,instance,span,sha,state,expires,info,preview) VALUES(?,?,?,?,?,?,?,?,?)",
            params![w.id,w.rev,w.instance,self.span,self.sha256,initial,expires,info.to_string(),preview])?;
        store::record(c, w, "guard.request", info)?;
        Ok(initial)
    }

    fn current(&self, c: &Connection, w: &Work) -> Result<bool> {
        let cur = store::load(c, &w.id)?;
        Ok(cur.status == "running"
            && cur.rev == w.rev
            && cur.instance == w.instance
            && cur.change_scope == w.change_scope
            && cur.thread == self.thread
            && cur.turn == self.turn
            && !cancelled(c, w)?)
    }

    fn state(&self, c: &Connection, w: &Work, expires: i64) -> Result<String> {
        Ok(c.query_row(
            "SELECT state FROM tool_grants WHERE work=? AND rev=? AND instance=? AND span=?
             AND sha=? AND expires=? AND json_extract(info,'$.turn')=?",
            params![
                w.id,
                w.rev,
                w.instance,
                self.span,
                self.sha256,
                expires,
                self.turn
            ],
            |r| r.get(0),
        )?)
    }
}

fn cancelled(c: &Connection, w: &Work) -> Result<bool> {
    // Cancellation intent is terminal for this revision, even if the interrupt fails.
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM commands WHERE work=? AND rev=? AND kind='cancel')",
        params![w.id, w.rev],
        |r| r.get(0),
    )?)
}

struct Deadline {
    end: Instant,
    expires: i64,
}
impl Deadline {
    fn new(start: Instant, launched: Instant, limit_ms: u64) -> Self {
        let mut ttl = Duration::from_secs(120);
        if limit_ms > 0 {
            ttl = ttl.min(
                Duration::from_millis(limit_ms).saturating_sub(start.duration_since(launched)),
            );
        }
        Self {
            end: start + ttl,
            expires: now() + ttl.as_millis() as i64,
        }
    }
    fn live(&self) -> bool {
        Instant::now() < self.end && now() < self.expires
    }
}

fn admit(
    db: &mut Connection,
    io: &mut impl Write,
    w: &Work,
    req: &Request,
    count: u64,
    link: &Link,
) -> Result<()> {
    let start = Instant::now();
    let deadline = Deadline::new(start, link.started, w.schedule.time_limit_ms);
    let expires = deadline.expires;
    let span = req.span;
    ensure!(
        (w.guard.tools() || w.change_scope.is_some())
            && span > 0
            && !req.thread.is_empty()
            && !req.turn.is_empty()
            && !req.tool.is_empty()
            && forge_observer::ident(&req.tool) == req.tool
            && forge_observer::ident(&req.call) == req.call
            && req.sha256.len() == 64
            && req.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
        "无效的工具请求"
    );
    loop {
        let cur = store::load(db, &w.id)?;
        if cur.status != "starting" {
            break;
        }
        if cur.instance != w.instance
            || cur.rev != w.rev
            || !link.active()
            || !deadline.live()
            || start.elapsed() >= Duration::from_secs(8)
            || cancelled(db, w)?
        {
            return answer(io, span, false);
        }
        thread::sleep(Duration::from_millis(25));
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if !req.current(&tx, w)? || !link.active() || !deadline.live() {
        drop(tx);
        return answer(io, span, false);
    }
    let initial = req.register(&tx, w, count, expires)?;
    tx.commit()?;

    if initial == "pending" {
        while link.active()
            && deadline.live()
            && req.state(db, w, expires)? == "pending"
            && req.current(db, w)?
        {
            thread::sleep(Duration::from_millis(80));
        }
    }
    finish(db, io, w, req, link, &deadline, initial)
}

fn finish(
    db: &mut Connection,
    io: &mut impl Write,
    w: &Work,
    req: &Request,
    link: &Link,
    deadline: &Deadline,
    initial: &str,
) -> Result<()> {
    let span = req.span;
    let expires = deadline.expires;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let state = req.state(&tx, w, expires)?;
    let allow = initial != "deny"
        && state == "allow"
        && req.current(&tx, w)?
        && link.active()
        && deadline.live();
    let final_state = if allow {
        "granted"
    } else if state == "deny" {
        "declined"
    } else {
        "expired"
    };
    tx.execute(
        "UPDATE tool_grants SET state=?,preview='' WHERE instance=? AND span=?",
        params![final_state, w.instance, span],
    )?;
    store::record(
        &tx,
        w,
        "guard.decision",
        json!({"instance":w.instance,"span":span,"state":final_state,"sha256":req.sha256}),
    )?;
    tx.commit()?;
    if !allow {
        return answer(io, span, false);
    }

    // The decision must already be durable. Reserve the writer again so a cancel
    // cannot commit between this last check and the single bounded socket write.
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let valid = req.state(&tx, w, deadline.expires)? == "granted" && req.current(&tx, w)?;
    let active = link
        .active
        .lock()
        .map_err(|_| anyhow::anyhow!("控制通道已关闭"))?;
    answer(io, req.span, valid && *active && deadline.live())
}
pub fn decide(c: &Connection, w: &Work, q: &Value, op: &str) -> Result<()> {
    let state = match text(q, "choice") {
        "allow" => "allow",
        "deny" => "deny",
        _ => bail!("请选择允许一次或拒绝"),
    };
    ensure!(
        w.status == "running" && q["instance"] == w.instance && q["turn"] == w.turn,
        "执行实例或轮次已变更"
    );
    ensure!(!cancelled(c, w)?, "本轮已请求取消");
    if w.change_scope.is_some() && state == "allow" {
        ensure!(
            q["reviewToken"] == w.review_token(),
            "请重新检查当前计划和权限后再批准"
        );
    }
    let n = c.execute(
        "UPDATE tool_grants SET state=?,preview='' WHERE work=? AND rev=? AND instance=?
         AND span=? AND sha=? AND state='pending' AND expires>? AND json_extract(info,'$.turn')=?",
        params![
            state,
            w.id,
            w.rev,
            w.instance,
            q["span"].as_u64(),
            text(q, "sha256"),
            now(),
            w.turn
        ],
    )?;
    ensure!(n == 1, "工具请求不存在、已决定或已过期");
    store::record(
        c,
        w,
        "guard.voted",
        json!({"op":op,"instance":w.instance,"span":q["span"],"state":state}),
    )
}
pub fn pending(c: &Connection, id: Option<&str>) -> Result<Vec<Value>> {
    let mut stmt = c.prepare(
        "SELECT w.id,w.status,w.body,g.rev,g.info,g.preview,g.instance FROM tool_grants g JOIN works w ON w.id=g.work
         WHERE g.state='pending' AND g.expires>? AND (? IS NULL OR g.work=?)
         AND w.status='running'
         AND NOT EXISTS(SELECT 1 FROM commands WHERE work=g.work AND rev=g.rev AND kind='cancel')
         ORDER BY g.rowid",
    )?;
    let mut rows = stmt.query(params![now(), id, id])?;
    let mut items = vec![];
    while let Some(row) = rows.next()? {
        let Some(work) = store::work_record(row)? else {
            continue;
        };
        if row.get::<_, u64>(3)? != work.rev || row.get::<_, String>(6)? != work.instance {
            continue;
        }
        let mut v: Value = serde_json::from_str(&row.get::<_, String>(4)?)?;
        if v["turn"].as_str() != Some(work.turn.as_str()) {
            continue;
        }
        v["id"] = json!(work.id);
        v["rev"] = json!(work.rev);
        if id.is_some() {
            v["reviewToken"] = json!(work.review_token());
            v["preview"] = json!(row.get::<_, String>(5)?);
        }
        items.push(v);
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(review_all: bool) -> Result<(Connection, Work, Link, Request, Deadline)> {
        let c = Connection::open_in_memory()?;
        c.execute_batch(
            "PRAGMA foreign_keys=ON;
             CREATE TABLE works(id TEXT PRIMARY KEY,status TEXT,updated INTEGER,body TEXT);
             CREATE TABLE events(seq INTEGER PRIMARY KEY,work TEXT,rev INTEGER,at INTEGER,kind TEXT,body TEXT);
             CREATE TABLE commands(work TEXT,rev INTEGER,kind TEXT,state TEXT);
             CREATE TABLE tool_grants(work TEXT,rev INTEGER,instance TEXT,span INTEGER,sha TEXT,state TEXT,
                 expires INTEGER,info TEXT,preview TEXT,PRIMARY KEY(instance,span));",
        )?;
        let mut w = Work {
            id: "local".into(),
            rev: 2,
            instance: id(),
            status: "running".into(),
            thread: "thread".into(),
            turn: "turn".into(),
            guard: Rules {
                review_all,
                max_tools: 1,
                ..Default::default()
            },
            ..Default::default()
        };
        store::save(&c, &mut w)?;
        let link = Link {
            active: Mutex::new(true),
            ready: AtomicBool::new(true),
            started: Instant::now(),
        };
        let input =
            "*** Begin Patch\n*** Add File: checkpoint-2.md\n+# 桌面演示 · 核验 2\n*** End Patch";
        let req = serde_json::from_value(json!({"span":17,"thread":w.thread,"turn":w.turn,
            "call":"forge_local_2_patch","tool":"apply_patch","bytes":input.len(),
            "sha256":forge_observer::digest(input.as_bytes()),"preview":input}))?;
        let deadline = Deadline::new(Instant::now(), link.started, 0);
        Ok((c, w, link, req, deadline))
    }

    #[test]
    fn reviewed_patch_is_one_shot() -> Result<()> {
        let (mut c, w, link, req, deadline) = fixture(true)?;
        let initial = req.register(&c, &w, 1, deadline.expires)?;
        assert_eq!(initial, "pending");
        assert!(pending(&c, None)?[0].get("preview").is_none());
        let mut vote = pending(&c, Some(&w.id))?.remove(0);
        assert_eq!(vote["preview"].as_str(), req.preview.as_deref());
        vote["choice"] = json!("allow");
        vote["sha256"] = json!(hash("different"));
        assert!(decide(&c, &w, &vote, "wrong").is_err());
        vote["sha256"] = json!(req.sha256);
        decide(&c, &w, &vote, "yes")?;
        assert!(decide(&c, &w, &vote, "again").is_err());
        let mut reply = Vec::new();
        finish(&mut c, &mut reply, &w, &req, &link, &deadline, initial)?;
        assert_eq!(reply, [0, 0, 0, 0, 0, 0, 0, 17, 1]);
        assert_eq!(req.state(&c, &w, deadline.expires)?, "granted");
        assert!(admit(&mut c, &mut reply, &w, &req, 2, &link).is_err());
        assert_eq!(reply.len(), 9);
        Ok(())
    }

    #[test]
    fn stale_or_cancelled_preview_cannot_be_voted() -> Result<()> {
        let (mut c, mut w, link, req, deadline) = fixture(true)?;
        let initial = req.register(&c, &w, 1, deadline.expires)?;
        let mut vote = pending(&c, Some(&w.id))?.remove(0);
        vote["choice"] = json!("allow");
        w.turn = "new-turn".into();
        store::save(&c, &mut w)?;
        vote["turn"] = json!(w.turn);
        assert!(pending(&c, None)?.is_empty());
        assert!(decide(&c, &w, &vote, "stale").is_err());
        w.turn = req.turn.clone();
        store::save(&c, &mut w)?;
        vote["turn"] = json!(w.turn);
        c.execute_batch(
            "INSERT INTO commands VALUES('local',1,'cancel','ack'),('local',2,'steer','pending')",
        )?;
        assert_eq!(pending(&c, None)?.len(), 1);
        c.execute_batch("INSERT INTO commands VALUES('local',2,'cancel','pending')")?;
        assert!(pending(&c, Some(&w.id))?.is_empty());
        assert!(decide(&c, &w, &vote, "late").is_err());
        let mut reply = Vec::new();
        finish(&mut c, &mut reply, &w, &req, &link, &deadline, initial)?;
        assert_eq!(reply, [0, 0, 0, 0, 0, 0, 0, 17, 0]);
        assert_eq!(req.state(&c, &w, deadline.expires)?, "expired");
        assert!(c.query_row("SELECT preview='' FROM tool_grants", [], |r| {
            r.get::<_, bool>(0)
        })?);
        Ok(())
    }

    #[test]
    fn cancellation_after_last_decision_check_blocks_reply() -> Result<()> {
        let (mut c, w, link, req, _) = fixture(false)?;
        // Inject cancellation after computing the grant, visible at commit, without racing sleeps.
        c.execute_batch(
            "CREATE TRIGGER late_cancel AFTER INSERT ON events
            WHEN NEW.kind='guard.decision' AND json_extract(NEW.body,'$.state')='granted'
            BEGIN INSERT INTO commands VALUES(NEW.work,NEW.rev,'cancel','sending'); END;",
        )?;
        let mut reply = Vec::new();
        admit(&mut c, &mut reply, &w, &req, 1, &link)?;
        assert!(cancelled(&c, &w)?);
        assert_eq!(reply, [0, 0, 0, 0, 0, 0, 0, 17, 0]);
        Ok(())
    }

    #[test]
    fn automatic_grants_respect_the_dispatch_limit() -> Result<()> {
        let (mut c, w, link, mut req, _) = fixture(false)?;
        let mut reply = Vec::new();
        admit(&mut c, &mut reply, &w, &req, 1, &link)?;
        assert_eq!(reply, [0, 0, 0, 0, 0, 0, 0, 17, 1]);
        reply.clear();
        // Dispatch numbers need not arrive in increasing order on a shared link.
        req.span = 12;
        admit(&mut c, &mut reply, &w, &req, 2, &link)?;
        assert_eq!(reply, [0, 0, 0, 0, 0, 0, 0, 12, 0]);
        Ok(())
    }

    #[test]
    fn failed_commit_and_short_write_do_not_send_permission() -> Result<()> {
        let (mut c, w, link, req, _) = fixture(false)?;
        c.execute_batch(
            "CREATE TABLE checks(id TEXT REFERENCES works(id) DEFERRABLE INITIALLY DEFERRED);
            CREATE TRIGGER fail_commit AFTER INSERT ON events WHEN NEW.kind='guard.decision'
            BEGIN INSERT INTO checks VALUES('missing'); END;",
        )?;
        let mut reply = Vec::new();
        assert!(admit(&mut c, &mut reply, &w, &req, 1, &link).is_err());
        assert!(reply.is_empty());
        let mut prefix = [0u8; 8];
        assert!(answer(&mut &mut prefix[..], req.span, true).is_err());
        assert_eq!(prefix, req.span.to_be_bytes());
        Ok(())
    }

    #[test]
    fn time_limit_link_and_thread_can_only_restrict_a_grant() -> Result<()> {
        let start = Instant::now();
        let capped = Deadline::new(start + Duration::from_millis(800), start, 1000);
        assert_eq!(capped.end, start + Duration::from_secs(1));
        assert_eq!(
            Deadline::new(start, start, 0).end,
            start + Duration::from_secs(120)
        );
        for cause in ["clock", "elapsed", "closed", "thread"] {
            let (mut c, mut w, link, req, mut deadline) = fixture(false)?;
            match cause {
                "clock" => deadline.expires = now(),
                "elapsed" => deadline.end = Instant::now(),
                "closed" => *link.active.lock().unwrap() = false,
                _ => {
                    w.thread = "other".into();
                    store::save(&c, &mut w)?;
                }
            }
            let initial = req.register(&c, &w, 1, deadline.expires)?;
            let mut reply = Vec::new();
            finish(&mut c, &mut reply, &w, &req, &link, &deadline, initial)?;
            assert_eq!(reply, [0, 0, 0, 0, 0, 0, 0, 17, 0], "{cause}");
        }
        Ok(())
    }

    #[test]
    fn review_rejects_hidden_or_incomplete_previews() -> Result<()> {
        let (c, mut w, _, mut req, deadline) = fixture(true)?;
        req.sha256 = hash("different");
        assert_eq!(req.policy(&w.guard, 1), ("deny", "incomplete"));
        assert!(sensitive_preview(r#"{"pass\u0077ord":"fixture"}"#));
        let input = r#"{"cmd":"echo {\"password\":\"fixture\"}"}"#;
        req.preview = Some(input.into());
        req.bytes = input.len() as u64;
        req.sha256 = hash(input);
        assert_eq!(req.register(&c, &w, 1, deadline.expires)?, "deny");
        assert!(c.query_row(
            "SELECT preview='' AND instr(info,'fixture')=0 FROM tool_grants",
            [],
            |r| r.get::<_, bool>(0)
        )?);
        req.preview = None;
        req.bytes = 0;
        req.sha256 = hash("");
        assert_eq!(req.policy(&w.guard, 1), ("deny", "incomplete"));
        req.bytes = 12289;
        req.sha256 = hash("x".repeat(12286) + "汉");
        assert_eq!(req.policy(&w.guard, 1), ("deny", "incomplete"));
        w.guard.review_all = false;
        assert_eq!(req.policy(&w.guard, 1), ("allow", "policy"));
        assert_eq!(req.policy(&w.guard, 2), ("deny", "limit"));
        w.guard.deny_tools.push(req.tool.clone());
        assert_eq!(req.policy(&w.guard, 1), ("deny", "denied"));
        Ok(())
    }
}
