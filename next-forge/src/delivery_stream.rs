//! Bounded delivery of high-volume public command text. A writer batches across
//! jobs, and acknowledges only after both the event and the payload are durable.
use crate::{
    store::{self, Work},
    *,
};
use anyhow::{Context, bail};
use forge_observer::StreamMeter;
use rusqlite::{Connection, params};
use std::{
    collections::HashMap,
    sync::{
        OnceLock,
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

type Ack = std::result::Result<(), String>;
struct Row {
    queued: Instant,
    _bytes: pressure::Lease<'static>,
    kind: String,
    work: String,
    rev: u64,
    at: i64,
    body: String,
    block: Option<Vec<u8>>,
    ack: SyncSender<Ack>,
}
static QUEUE: OnceLock<SyncSender<Row>> = OnceLock::new();
fn queue() -> &'static SyncSender<Row> {
    QUEUE.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel(128);
        thread::spawn(move || writer(rx));
        tx
    })
}
pub(crate) fn wal_metrics() -> Value {
    let bytes = fs::metadata(root().join("forge.db-wal"))
        .ok()
        .map(|v| v.len());
    json!({"bytes":bytes,"strategy":"inline"})
}
fn writer(rx: Receiver<Row>) {
    let mut conn = None;
    while let Ok(first) = rx.recv() {
        let mut batch = vec![first];
        let deadline = Instant::now() + Duration::from_millis(3);
        while batch.len() < 128 {
            let Ok(row) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            else {
                break;
            };
            batch.push(row);
        }
        timing::QUEUE.finish(batch[0].queued);
        let result = write_batch(&mut conn, &batch).map_err(|e| format!("{e:#}"));
        if result.is_err() {
            conn = None;
        }
        for row in batch {
            let _ = row.ack.send(result.clone());
        }
    }
}
fn write_batch(conn: &mut Option<Connection>, rows: &[Row]) -> Result<()> {
    if conn.is_none() {
        *conn = Some(store::db()?);
    }
    let start = Instant::now();
    let _turn = store::write_turn();
    let tx = conn
        .as_mut()
        .unwrap()
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    timing::LOCK.finish(start);
    let writing = Instant::now();
    {
        let mut insert =
            tx.prepare_cached("INSERT INTO events(work,rev,at,kind,body) VALUES(?,?,?,?,?)")?;
        let mut put = tx.prepare_cached("INSERT INTO output_blocks(seq,data) VALUES(?,?)")?;
        for row in rows {
            let seq = insert.insert(params![row.work, row.rev, row.at, row.kind, row.body])?;
            if let Some(data) = &row.block {
                put.execute(params![seq, data])?;
            }
        }
    }
    timing::INSERT.finish(writing);
    let commit = Instant::now();
    tx.commit()?;
    timing::COMMIT.finish(commit);
    Ok(())
}
#[derive(Default)]
struct Capture {
    raw: StreamMeter,
    changed: u64,
}
pub(crate) struct Pipe {
    pending: usize,
    ack: SyncSender<Ack>,
    answers: Receiver<Ack>,
    captures: HashMap<String, Capture>,
}
impl Pipe {
    pub fn new() -> Self {
        let (ack, answers) = mpsc::sync_channel(8);
        Self {
            pending: 0,
            ack,
            answers,
            captures: HashMap::new(),
        }
    }
    pub fn drain(&mut self) -> Result<()> {
        while self.pending > 0 {
            let result = self
                .answers
                .recv_timeout(Duration::from_secs(15))
                .context("输出写入器已断开")?;
            self.pending -= 1;
            if let Err(e) = result {
                bail!("命令输出事务失败 {e}");
            }
        }
        Ok(())
    }
    pub fn push(&mut self, w: &Work, p: &Value, at: i64) -> Result<()> {
        let raw = p["delta"].as_str().context("输出内容缺失")?;
        let item = p["itemId"].as_str().context("命令标识缺失")?;
        ensure!(!item.is_empty() && item.len() <= 1024, "输出命令标识异常");
        let stored = clean(raw);
        let meter = self.captures.entry(item.to_owned()).or_default();
        meter.raw.add(raw.as_bytes());
        meter.changed += u64::from(stored != raw);
        let mut v = json!({"thread":w.thread,"turn":w.turn,"instance":w.instance,
            "payload":{"threadId":w.thread,"turnId":w.turn,"itemId":item}});
        let block = if stored.len() >= 1536 {
            let packed = miniz_oxide::deflate::compress_to_vec(stored.as_bytes(), 1);
            let compressed = packed.len() < stored.len();
            v["outputBlock"] = json!({"bytes":stored.len(),"sha256":hash(stored.as_bytes()),"codec":if compressed{"deflate"}else{"raw"}});
            v["payload"]["delta"] = json!(clip(&stored, 128));
            Some(if compressed {
                packed
            } else {
                stored.into_bytes()
            })
        } else {
            v["payload"]["delta"] = Value::String(stored);
            None
        };
        self.queue_row(w, "item/commandExecution/outputDelta", at, v, block)
    }
    pub fn public(&mut self, w: &Work, kind: &str, captured: i64, v: Value) -> Result<()> {
        self.queue_row(w, kind, captured, v, None)?;
        if !kind.ends_with("/delta") {
            self.drain()?;
        }
        Ok(())
    }
    fn queue_row(
        &mut self,
        w: &Work,
        kind: &str,
        at: i64,
        v: Value,
        block: Option<Vec<u8>>,
    ) -> Result<()> {
        let body = v.to_string();
        let charge =
            body.capacity() + block.as_ref().map_or(0, Vec::capacity) + w.id.len() + kind.len();
        let row = Row {
            queued: Instant::now(),
            _bytes: pressure::OUTPUT.claim(charge)?,
            kind: kind.to_owned(),
            work: w.id.clone(),
            rev: w.rev,
            at,
            body,
            block,
            ack: self.ack.clone(),
        };
        // Managed in-process tests have thread-local stores. Keep the real
        // batch transaction on their thread, never on the global host writer.
        #[cfg(test)]
        if TEST_ROOT.with_borrow(Option::is_some) {
            return write_batch(&mut None, &[row]);
        }
        queue()
            .send(row)
            .map_err(|_| anyhow::anyhow!("输出写入器退出"))?;
        self.pending += 1;
        if self.pending >= 8 {
            self.drain()?;
        }
        Ok(())
    }
    pub fn close_item(&mut self, id: &str) -> Value {
        let source = self.captures.remove(id).unwrap_or_default();
        json!({"captured":source.raw.count(),"redacted":source.changed})
    }
}
impl Drop for Pipe {
    fn drop(&mut self) {
        let _ = self.drain();
    }
}

pub(crate) fn expand(c: &Connection, seq: i64, v: &mut Value) -> Result<()> {
    if !v["outputBlock"].is_object() {
        return Ok(());
    }
    let meta = &v["outputBlock"];
    let size = meta["bytes"]
        .as_u64()
        .filter(|n| *n <= 16 * 1024 * 1024)
        .context("输出块长度无效")? as usize;
    let data: Vec<u8> = c
        .prepare_cached("SELECT data FROM output_blocks WHERE seq=?")?
        .query_row([seq], |r| r.get(0))
        .with_context(|| format!("缺失输出块 #{seq}"))?;
    let bytes = match text(meta, "codec") {
        "raw" => data,
        "deflate" => miniz_oxide::inflate::decompress_to_vec_with_limit(&data, size)
            .map_err(|_| anyhow::anyhow!("输出块无法解压 #{seq}"))?,
        _ => bail!("未知输出格式 #{seq}"),
    };
    ensure!(
        bytes.len() == size && hash(&bytes) == meta["sha256"],
        "输出块核对失败 #{seq}"
    );
    v["payload"]["delta"] = Value::String(String::from_utf8(bytes)?);
    v.as_object_mut().unwrap().remove("outputBlock");
    Ok(())
}

/// A bounded cross-work feed. The cursor is global, including when id is supplied.
/// High volume deltas stay in events. Never return event bodies in this feed.
pub(crate) fn pulse(c: &Connection, q: &Value) -> Result<Value> {
    let after = q["after"].as_i64().unwrap_or_default();
    ensure!(after >= 0, "无效游标");
    let limit = q["limit"].as_i64().unwrap_or(100).clamp(1, 500);
    let top: i64 = c.query_row("SELECT coalesce(max(seq),0) FROM events", [], |r| r.get(0))?;
    let mut stmt=c.prepare("SELECT seq,work,rev,at,kind FROM events INDEXED BY pulse WHERE seq>? AND seq<=? AND kind NOT IN ('item/commandExecution/outputDelta','item/agentMessage/delta','item/plan/delta','files.activity','turn/diff/updated') AND (?='' OR work=?) ORDER BY seq LIMIT ?")?;
    let id = text(q, "id");
    let mut out=stmt.query_map(params![after,top,id,id,limit+1],|r|Ok(json!({"seq":r.get::<_,i64>(0)?,"id":r.get::<_,String>(1)?,"rev":r.get::<_,u64>(2)?,"at":r.get::<_,i64>(3)?,"kind":r.get::<_,String>(4)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let more = out.len() > limit as usize;
    if more {
        out.pop();
    }
    let cursor = if more {
        out.last().unwrap()["seq"].clone()
    } else {
        json!(top.max(after))
    };
    Ok(json!({"cursor":cursor,"more":more,"events":out}))
}

pub(crate) fn expand_or_flag(c: &Connection, seq: i64, v: &mut Value) -> bool {
    if let Err(e) = expand(c, seq, v) {
        v["payload"]["delta"] = Value::Null;
        v["unavailable"] = json!(e.to_string());
        return false;
    }
    true
}
