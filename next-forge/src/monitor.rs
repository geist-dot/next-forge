//! Source replay and validation. Local event cursors never serve as source sequence numbers.
use crate::{
    store::{self, Work, db, record},
    *,
};
use anyhow::{Context, bail};
use forge_observer::{Fact, LIMIT, Record, SCHEMA, ident};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    fs::File,
    io::{BufRead, BufReader, Read},
    time::{Duration, Instant},
};

pub fn path(w: &Work) -> PathBuf {
    w.dir().join(format!("{}.ndjson", w.instance))
}

/// Check capability before sending any task text to this instance.
pub fn require_archive(w: &Work, pid: u32) -> Result<()> {
    if w.schedule.archive_mib == 0 {
        return Ok(());
    }
    let mut line = Vec::new();
    BufReader::new(File::open(path(w)).context("核心未声明归档能力")?)
        .take(LIMIT)
        .read_until(b'\n', &mut line)?;
    let rec: Record = serde_json::from_slice(&line)?;
    Chain::default().check(&rec, w, pid)?;
    ensure!(
        matches!(rec.frame.fact,Fact::Hello{archive_mib:Some(n),..} if n==w.schedule.archive_mib),
        "核心不支持所需的原始输出保护，未派发"
    );
    Ok(())
}
#[derive(Default)]
struct Chain {
    n: u64,
    last: String,
    us: u64,
    started: bool,
    ended: bool,
    excluded: u64,
}
impl Chain {
    fn check(&mut self, r: &Record, w: &Work, pid: u32) -> Result<bool> {
        let f = &r.frame;
        ensure!(f.schema == SCHEMA, "不支持的源版本");
        ensure!(
            f.instance == w.instance && f.pid == pid,
            "执行代次或进程不匹配"
        );
        ensure!(
            f.seq == self.n + 1,
            "期望源序号 {}，收到 {}",
            self.n + 1,
            f.seq
        );
        ensure!(f.elapsed_us >= self.us, "源单调时钟倒退");
        ensure!(
            f.previous == self.last && f.checksum()? == r.checksum,
            "记录摘要或前序引用不符"
        );
        ensure!(
            ident(&f.call) == f.call && ident(&f.thread) == f.thread && ident(&f.turn) == f.turn,
            "标识格式异常"
        );
        let hello = matches!(f.fact, Fact::Hello { .. });
        ensure!(hello == (f.seq == 1), "源握手次序异常");
        let same = hello || (!w.turn.is_empty() && f.thread == w.thread && f.turn == w.turn);
        if same {
            let digest = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
            let valid = |s: &str| !s.is_empty() && ident(s) == s;
            match &f.fact {
                Fact::StreamOpened { channel } => ensure!(
                    f.span > 0 && matches!(channel.as_str(), "unified" | "stdout" | "stderr"),
                    "输出通道无效"
                ),
                Fact::StreamMeasured {
                    channel,
                    collected,
                    received,
                    emitted,
                    public_text,
                    archive,
                    closed,
                    ..
                } => ensure!(
                    f.span > 0
                        && matches!(channel.as_str(), "unified" | "stdout" | "stderr")
                        && [collected, received, emitted, public_text]
                            .iter()
                            .all(|v| digest(&v.sha256))
                        && emitted.bytes <= received.bytes
                        && received.bytes <= collected.bytes
                        && public_text.chunks == emitted.chunks
                        && archive.as_ref().is_none_or(|a| a.valid()
                            && a.bytes <= collected.bytes
                            && (a.state != forge_observer::archive::State::Sealed
                                || (*closed
                                    && a.bytes == collected.bytes
                                    && a.sha256 == collected.sha256))),
                    "输出计数异常"
                ),
                Fact::ToolDecision { sha256, .. } => {
                    ensure!(digest(sha256) && f.span > 0, "工具决定未关联")
                }
                Fact::GenerationSlot {
                    number,
                    limit,
                    allowed,
                } => ensure!(
                    *number > 0 && *limit > 0 && *allowed == (*number <= *limit),
                    "生成额度记录异常"
                ),
                Fact::CellOpened { cell } | Fact::CellObserved { cell, .. } => {
                    ensure!(valid(cell), "单元标识异常")
                }
                Fact::CellMember { cell, runtime } => {
                    ensure!(valid(cell) && valid(runtime), "嵌套标识异常")
                }
                Fact::PollSession { original, .. } => ensure!(valid(original), "命令引用异常"),
                Fact::PatchEffect {
                    target,
                    before,
                    after,
                } => ensure!(
                    digest(target)
                        && before.as_deref().is_none_or(digest)
                        && after.as_deref().is_none_or(digest),
                    "补丁摘要异常"
                ),
                Fact::ContextIndex {
                    request,
                    offset,
                    total,
                    entries,
                } => ensure!(
                    *request > 0
                        && *request < f.seq
                        && entries.len() <= 20
                        && *offset <= 500
                        && *offset + entries.len() as u64 <= *total
                        && entries.iter().all(|p| matches!(
                            p.role.as_str(),
                            "instructions" | "user" | "developer"
                        ) && digest(&p.sha256)),
                    "输入索引无效"
                ),
                Fact::RequestShape {
                    request, previous, ..
                } => ensure!(
                    *request > 0 && *request < f.seq && previous.as_deref().is_none_or(digest),
                    "前序请求异常"
                ),
                Fact::Response {
                    request,
                    fingerprint,
                    ..
                } => ensure!(
                    *request > 0 && *request < f.seq && fingerprint.as_deref().is_none_or(digest),
                    "响应引用异常"
                ),
                Fact::Proposal {
                    request,
                    proposed,
                    tool,
                } => ensure!(
                    *request > 0 && *request < f.seq && valid(proposed) && valid(tool),
                    "动作来源异常"
                ),
                Fact::Hello { core, archive_mib } => ensure!(
                    archive_mib.is_none_or(|m| (1..=forge_observer::archive::MAX_MIB).contains(&m))
                        && core.len() <= 32
                        && core.bytes().all(|b| b.is_ascii_digit() || b == b'.')
                        && f.thread.is_empty()
                        && f.turn.is_empty(),
                    "源握手无效"
                ),
                Fact::TurnStarted => {
                    ensure!(!self.started && !self.ended, "开轮重复");
                    self.started = true;
                }
                Fact::TurnEnded { .. } => {
                    ensure!(!self.ended, "重复终态");
                    self.ended = true;
                }
                Fact::Dispatched { tool, .. } => ensure!(
                    f.span == f.seq && !f.call.is_empty() && ident(tool) == *tool,
                    "调用标识异常"
                ),
                Fact::RequestEncoded { sha256, .. } => ensure!(
                    sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit()),
                    "请求摘要异常"
                ),
                Fact::Included { request } | Fact::StreamReturned { request, .. } => {
                    ensure!(*request > 0 && *request < f.seq, "无效请求引用")
                }
                _ => {}
            }
            ensure!(
                f.span <= f.seq && (f.span == 0) == f.call.is_empty(),
                "调用引用异常"
            );
        } else {
            self.excluded += 1;
        }
        self.n = f.seq;
        self.us = f.elapsed_us;
        self.last = r.checksum.clone();
        Ok(same)
    }
}
struct Reader {
    pid: u32,
    file: Option<BufReader<File>>,
    partial: Vec<u8>,
    chain: Chain,
    issue: Option<String>,
}
impl Reader {
    fn new(pid: u32) -> Self {
        Self {
            pid,
            file: None,
            partial: vec![],
            chain: Chain::default(),
            issue: None,
        }
    }
    // Parse only complete, bounded lines. A bad link stops the confirmed prefix even at EOF.
    fn batch(&mut self, w: &Work) -> Result<bool> {
        if self.file.is_none() {
            match File::open(path(w)) {
                Ok(f) => self.file = Some(BufReader::new(f)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(e) => return Err(e.into()),
            }
        }
        let file = self.file.as_mut().unwrap();
        let mut batch = vec![];
        for _ in 0..128 {
            let n = file
                .by_ref()
                .take(LIMIT - self.partial.len() as u64)
                .read_until(b'\n', &mut self.partial)?;
            if self.partial.last() != Some(&b'\n') {
                if self.partial.len() as u64 >= LIMIT {
                    self.issue = Some("源记录超限".into());
                }
                break;
            }
            if n == 0 {
                break;
            }
            let parsed = serde_json::from_slice::<Record>(&self.partial)
                .map_err(|_| anyhow::anyhow!("无法解析源记录"))
                .and_then(|r| self.chain.check(&r, w, self.pid).map(|same| (r, same)));
            self.partial.clear();
            match parsed {
                Ok(pair) => batch.push(pair),
                Err(e) => {
                    self.issue = Some(e.to_string());
                    break;
                }
            }
        }
        let full = batch.len() == 128;
        if !batch.is_empty() {
            store::tx(|c| {
                for (r, same) in &batch {
                    commit(c, w, r, *same)?;
                }
                Ok(())
            })?;
        }
        Ok(full && self.issue.is_none())
    }
}

fn commit(c: &Connection, w: &Work, r: &Record, same: bool) -> Result<()> {
    let f = &r.frame;
    let prior: Option<String> = c
        .query_row(
            "SELECT checksum FROM core_feed WHERE instance=? AND n=?",
            params![w.instance, f.seq],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(checksum) = prior {
        ensure!(checksum == r.checksum, "已提交的源序号 {} 内容冲突", f.seq);
        return Ok(());
    }
    let mut event = None;
    if same {
        let (kind, v) = projection(w, r)?;
        record(c, w, &kind, v)?;
        event = Some(c.last_insert_rowid());
    }
    c.execute(
        "INSERT INTO core_feed(instance,n,checksum,event) VALUES(?,?,?,?)",
        params![w.instance, f.seq, r.checksum, event],
    )?;
    Ok(())
}
fn projection(w: &Work, r: &Record) -> Result<(String, Value)> {
    let f = &r.frame;
    let mut v = serde_json::to_value(&f.fact)?;
    let kind = format!("core.{}", text(&v, "phase"));
    v["source"] = json!(f.seq);
    v["elapsedUs"] = json!(f.elapsed_us);
    v["sourceTime"] = json!(f.unix_ms);
    v["instance"] = json!(w.instance);
    v["pid"] = json!(f.pid);
    v["thread"] = json!(f.thread);
    v["turn"] = json!(f.turn);
    if f.span != 0 {
        v["span"] = json!(f.span);
        v["call"] = json!(f.call);
    }
    Ok((kind, v))
}

// Strict release checks never repair the database or trust a cached core.report.
pub(crate) struct Audit {
    pub instance: String,
    pub tail: String,
    pub records: u64,
    pub receipts: Vec<forge_observer::archive::Receipt>,
}
pub(crate) fn audit(c: &Connection, work: &Work) -> Result<Audit> {
    let mut w = work.clone();
    let pid = source(c, &mut w)?;
    ensure!(
        !w.thread.is_empty()
            && !w.turn.is_empty()
            && w.thread == work.thread
            && w.turn == work.turn,
        "源轮次与工作不一致"
    );
    let mut file = BufReader::new(File::open(path(&w)).context("无法读取原始施工记录")?);
    let mut line = Vec::new();
    let mut chain = Chain::default();
    let mut open = std::collections::HashMap::<(u64, String), u64>::new();
    let mut receipts = std::collections::BTreeMap::new();
    let mut query=c.prepare("SELECT f.n,f.checksum,f.event,e.kind,e.body FROM core_feed f LEFT JOIN events e ON e.seq=f.event AND e.work=? AND e.rev=? WHERE f.instance=? ORDER BY f.n")?;
    let mut rows = query.query(params![w.id, w.rev, w.instance])?;
    let mut projected = 0u64;
    let mut last = 0i64;
    loop {
        line.clear();
        if file.by_ref().take(LIMIT).read_until(b'\n', &mut line)? == 0 {
            break;
        }
        ensure!(line.last() == Some(&b'\n'), "源记录末尾不完整或超长");
        let r: Record = serde_json::from_slice(&line)?;
        let same = chain.check(&r, &w, pid)?;
        let stored = rows.next()?.context("源记录存在未入库部分")?;
        ensure!(
            stored.get::<_, u64>(0)? == chain.n && stored.get::<_, String>(1)? == chain.last,
            "源记录与索引不一致"
        );
        let seq = stored.get::<_, Option<i64>>(2)?;
        if !same {
            ensure!(seq.is_none(), "存在跨轮关联");
            continue;
        }
        let (kind, data) = projection(&w, &r)?;
        let event = seq.context("缺少源事件")?;
        ensure!(
            event > last
                && stored.get::<_, String>(3)? == kind
                && serde_json::from_str::<Value>(&stored.get::<_, String>(4)?)? == data,
            "源事件 #{} 与原始记录不一致",
            event
        );
        projected += 1;
        last = event;
        let span = r.frame.span;
        match r.frame.fact {
            Fact::StreamOpened { channel } => *open.entry((span, channel)).or_default() += 1,
            Fact::StreamMeasured {
                channel, archive, ..
            } => {
                let n = open
                    .get_mut(&(span, channel))
                    .context("没有对应的输出开始记录")?;
                *n = n.checked_sub(1).context("重复的输出测量")?;
                let receipt = archive.context("存在未开启归档的命令流")?;
                ensure!(
                    receipt.state == forge_observer::archive::State::Sealed,
                    "事件 #{event} 仅存前缀或归档失败"
                );
                ensure!(
                    receipts.insert(receipt.number, receipt).is_none(),
                    "归档编号重复"
                );
            }
            _ => {}
        }
    }
    let count:u64=c.query_row("SELECT count(*) FROM events WHERE work=? AND rev=? AND kind GLOB 'core.*' AND kind<>'core.report'",params![w.id,w.rev],|r|r.get(0))?;
    ensure!(
        chain.started && chain.ended && rows.next()?.is_none() && projected == count,
        "存在缺口、额外记录或轮次不完整"
    );
    ensure!(open.values().all(|n| *n == 0), "命令输出尚未闭合");
    Ok(Audit {
        instance: w.instance,
        tail: chain.last,
        records: chain.n,
        receipts: receipts.into_values().collect(),
    })
}

pub struct Live {
    inner: Reader,
    next: Instant,
}
impl Live {
    pub fn new(pid: u32) -> Self {
        Self {
            inner: Reader::new(pid),
            next: Instant::now(),
        }
    }
    pub fn poll(&mut self, w: &Work) {
        if w.turn.is_empty() || self.inner.issue.is_some() || Instant::now() < self.next {
            return;
        }
        self.next = Instant::now() + Duration::from_millis(30);
        if let Err(e) = self.inner.batch(w) {
            self.inner.issue = Some(clean(&e.to_string()));
        }
        if let Some(issue) = &self.inner.issue {
            let _ = db().and_then(|c| {
                record(
                    &c,
                    w,
                    "core.gap",
                    json!({"instance":w.instance,"reason":issue}),
                )
            });
        }
    }
}
fn source(c: &Connection, w: &mut Work) -> Result<u32> {
    let fetch = |kind: &str| -> Result<Value> {
        let s: String = c.query_row(
            "SELECT body FROM events WHERE work=? AND rev=? AND kind=? ORDER BY seq DESC LIMIT 1",
            params![w.id, w.rev, kind],
            |r| r.get(0),
        )?;
        Ok(serde_json::from_str(&s)?)
    };
    let launch = fetch("process.started")?;
    w.instance = text(&launch, "instance").to_string();
    ensure!(
        w.instance.len() == 32 && w.instance.bytes().all(|b| b.is_ascii_hexdigit()),
        "代次无效"
    );
    let binding = fetch("turn.accepted")
        .or_else(|_| fetch("turn.recovered"))
        .unwrap_or_default();
    w.turn = text(&binding, "turn").to_string();
    w.thread = text(&binding, "thread").to_string();
    Ok(launch["pid"].as_u64().context("缺少进程号")? as u32)
}
pub fn reconcile(id: &str, rev: u64, automatic: bool) -> Result<Value> {
    let c = db()?;
    let mut w = store::load(&c, id)?;
    ensure!(rev > 0 && rev <= w.rev, "轮次不存在");
    if !automatic
        && rev == w.rev
        && matches!(
            w.status.as_str(),
            "queued" | "starting" | "running" | "stopping"
        )
    {
        bail!("当前轮尚未停止，不能重放");
    }
    w.rev = rev;
    let pid = source(&c, &mut w)?;
    let mut reader = Reader::new(pid);
    while reader.batch(&w)? {}
    let ch = &reader.chain;
    let high: u64 = c.query_row(
        "SELECT coalesce(max(n),0) FROM core_feed WHERE instance=?",
        [&w.instance],
        |r| r.get(0),
    )?;
    let mut issue = reader.issue;
    if issue.is_none() && !reader.partial.is_empty() {
        issue = Some("末条源记录不完整".into());
    }
    if issue.is_none() && high > ch.n {
        issue = Some("源文件短于已提交前缀".into());
    }
    let state = if issue.is_some() {
        "gap"
    } else if ch.n == 0 {
        "unavailable"
    } else if w.turn.is_empty() {
        "unbound"
    } else if ch.started && ch.ended {
        "continuous"
    } else {
        "partial"
    };
    let v = json!({"state":state,"confirmed":ch.n,"committed":high,"lastChecksum":ch.last,"excluded":ch.excluded,
        "issue":issue,"turnStarted":ch.started,"turnEnded":ch.ended,"instance":w.instance,"pid":pid});
    store::tx(|c| {
        let prev:Option<String>=c.query_row("SELECT body FROM events WHERE work=? AND rev=? AND kind='core.report' ORDER BY seq DESC LIMIT 1",params![id,rev],|r|r.get(0)).optional()?;
        if prev.as_deref() != Some(&v.to_string()) {
            record(c, &w, "core.report", v.clone())?;
        }
        Ok(())
    })?;
    Ok(v)
}
// An instance owns one turn. Bind only after checking the entire source and the
// committed launch intent. No RPC acknowledgement or terminal state is inferred.
fn recover_binding(w: &Work) -> Result<()> {
    let c = db()?;
    let mut candidate = store::load(&c, &w.id)?;
    if candidate.rev != w.rev
        || candidate.instance != w.instance
        || !candidate.sent
        || !candidate.turn.is_empty()
        || candidate.thread.is_empty()
        || !path(w).is_file()
    {
        return Ok(());
    }
    let get = |kind: &str| -> Result<Value> {
        let mut st = c.prepare("SELECT body FROM events WHERE work=? AND rev=? AND kind=?")?;
        let mut rows = st.query(params![w.id, w.rev, kind])?;
        let row = rows.next()?.context("缺少绑定依据")?;
        let v: Value = serde_json::from_str(&row.get::<_, String>(0)?)?;
        ensure!(rows.next()?.is_none(), "存在多次派发或进程记录");
        Ok(v)
    };
    let launch = get("process.started")?;
    let intent = get("turn.dispatch")?;
    ensure!(
        launch["instance"] == w.instance
            && intent["instance"] == w.instance
            && intent["thread"] == candidate.thread
            && intent["rev"] == candidate.rev
            && get("thread.bound")?["thread"] == candidate.thread,
        "执行范围不一致"
    );
    let pid = launch["pid"].as_u64().context("缺少启动进程")? as u32;
    let mut reader = BufReader::new(File::open(path(w))?);
    let mut chain = Chain::default();
    let mut line = Vec::new();
    let mut source = 0;
    loop {
        line.clear();
        if reader.by_ref().take(LIMIT).read_until(b'\n', &mut line)? == 0 {
            break;
        }
        ensure!(line.last() == Some(&b'\n'), "源记录不完整");
        let r: Record = serde_json::from_slice(&line)?;
        if matches!(r.frame.fact, Fact::TurnStarted) {
            ensure!(
                candidate.turn.is_empty()
                    && r.frame.thread == candidate.thread
                    && !r.frame.turn.is_empty()
                    && r.frame.turn != candidate.previous,
                "核心开轮不唯一或已过期"
            );
            candidate.turn.clone_from(&r.frame.turn);
            source = r.frame.seq;
        }
        ensure!(chain.check(&r, &candidate, pid)?, "存在不属于本轮的源记录");
    }
    ensure!(chain.started && source > 1, "无唯一核心开轮凭证");
    store::edit(&w.id, w.rev, |c, t| {
        ensure!(
            t.turn.is_empty() && t.sent && t.instance == w.instance && t.thread == candidate.thread,
            "工作已变化"
        );
        t.turn = candidate.turn.clone();
        record(
            c,
            t,
            "turn.recovered",
            json!({"thread":t.thread,"turn":t.turn,"instance":t.instance,"source":source,"acknowledged":false}),
        )
    })
}
pub fn finish(w: &Work) {
    if let Err(e) = recover_binding(w) {
        let _ = db().and_then(|c| {
            record(
                &c,
                w,
                "turn.unbound",
                json!({"instance":w.instance,"issue":clean(&e.to_string())}),
            )
        });
    }
    if let Err(e) = reconcile(&w.id, w.rev, true) {
        let _=db().and_then(|c|record(&c,w,"core.report",json!({"instance":w.instance,"state":"unavailable","issue":clean(&clip(&e.to_string(),250))})));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_observer::Frame;
    fn work() -> Work {
        Work {
            id: "local".into(),
            instance: id(),
            rev: 1,
            turn: "turn".into(),
            thread: "thread".into(),
            ..Default::default()
        }
    }
    fn row(w: &Work, n: u64, prev: &str, fact: Fact) -> Record {
        let frame = Frame {
            schema: SCHEMA,
            instance: w.instance.clone(),
            pid: 123,
            seq: n,
            elapsed_us: n * 100,
            unix_ms: 5000 - n,
            previous: prev.into(),
            thread: if n == 1 {
                String::new()
            } else {
                w.thread.clone()
            },
            turn: if n == 1 {
                String::new()
            } else {
                w.turn.clone()
            },
            call: String::new(),
            span: 0,
            fact,
        };
        Record {
            checksum: frame.checksum().unwrap(),
            frame,
        }
    }
    #[test]
    fn scope_and_clock() {
        let w = work();
        let mut c = Chain::default();
        let hello = row(
            &w,
            1,
            "",
            Fact::Hello {
                archive_mib: None,
                core: "0.177.4".into(),
            },
        );
        assert!(c.check(&hello, &w, 123).unwrap());
        let bound = row(&w, 2, &hello.checksum, Fact::TurnStarted);
        assert!(c.check(&bound, &w, 124).is_err());
        let sibling = Work {
            thread: "side".into(),
            ..w.clone()
        };
        assert!(c.check(&bound, &work(), 123).is_err());
        assert_eq!(c.n, 1);
        let side = row(
            &sibling,
            2,
            &hello.checksum,
            Fact::TurnEnded { aborted: false },
        );
        assert!(!c.check(&side, &w, 123).unwrap());
        let active = row(&w, 3, &side.checksum, Fact::TurnStarted);
        assert!(c.check(&active, &w, 123).unwrap());
        assert!(!c.ended && c.started && c.excluded == 1);
        assert!(c.check(&active, &w, 123).is_err());
        let bad = row(&w, 4, &hello.checksum, Fact::TurnEnded { aborted: false });
        assert!(c.check(&bad, &w, 123).is_err());
        assert_eq!(c.n, 3);
    }
    #[test]
    fn atomic_cursor_and_replay() -> Result<()> {
        let w = work();
        let mut c = Connection::open_in_memory()?;
        c.execute_batch("CREATE TABLE events(seq INTEGER PRIMARY KEY,work TEXT,rev INTEGER,at INTEGER,kind TEXT,body TEXT);
            CREATE TABLE core_feed(instance TEXT,n INTEGER,checksum TEXT,event INTEGER,PRIMARY KEY(instance,n));")?;
        let hello = row(
            &w,
            1,
            "",
            Fact::Hello {
                archive_mib: None,
                core: "0.177.4".into(),
            },
        );
        {
            let t = c.transaction()?;
            commit(&t, &w, &hello, true)?;
            t.rollback()?;
        }
        for _ in 0..3 {
            let t = c.transaction()?;
            commit(&t, &w, &hello, true)?;
            t.commit()?;
        }
        let conflict = row(
            &w,
            1,
            "",
            Fact::Hello {
                archive_mib: None,
                core: "0.177.5".into(),
            },
        );
        assert!(commit(&c, &w, &conflict, true).is_err());
        assert_eq!(
            c.query_row("SELECT count(*) FROM events", [], |r| r.get::<_, i64>(0))?,
            1
        );
        assert_eq!(
            c.query_row("SELECT count(*) FROM core_feed", [], |r| r.get::<_, i64>(0))?,
            1
        );
        Ok(())
    }
}
