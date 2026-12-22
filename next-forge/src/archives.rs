//! Only the local application may request raw bytes. Never expose these
//! endpoints from the work-scoped MCP advisor or from the general event feed.
use crate::*;
use anyhow::Context;
use base64::{Engine, engine::general_purpose::STANDARD};
use forge_observer::{
    Fact, Frame, SCHEMA,
    archive::{PAGE, Reader, State},
};
use rusqlite::params;
pub fn query(q: &Value) -> Result<Value> {
    let rev = q["rev"].as_u64().context("请指定工作轮次")?;
    let seq = q["seq"].as_i64().context("请指定流测量事件序号")?;
    let id = text(q, "id");
    let (w, frame) = {
        let mut conn = store::db()?;
        let db = conn.transaction()?;
        let w = store::load(&db, id)?;
        ensure!(rev > 0 && rev <= w.rev && w.id == id, "工作或轮次不匹配");
        let (body,instance,n,previous,checksum):(String,String,u64,String,String)=db.query_row(
            "SELECT e.body,f.instance,f.n,p.checksum,f.checksum FROM events e
             JOIN core_feed f ON f.event=e.seq JOIN core_feed p ON p.instance=f.instance AND p.n=f.n-1
             WHERE e.work=? AND e.rev=? AND e.seq=? AND e.kind='core.stream_measured'",
            params![id,rev,seq],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?))
        ).context("此工作轮次无对应的源记录")?;
        let mut event: Value = serde_json::from_str(&body)?;
        ensure!(
            event["source"] == n && event["instance"] == instance,
            "测量来源发生变化"
        );
        let fields = event.as_object_mut().context("无效的测量记录")?;
        let mut take = |k: &str| fields.remove(k).context("测量字段缺失");
        let pid = serde_json::from_value(take("pid")?)?;
        let elapsed_us = serde_json::from_value(take("elapsedUs")?)?;
        let unix_ms = serde_json::from_value(take("sourceTime")?)?;
        let thread = serde_json::from_value(take("thread")?)?;
        let turn = serde_json::from_value(take("turn")?)?;
        let span = serde_json::from_value(take("span")?)?;
        let call = serde_json::from_value(take("call")?)?;
        take("instance")?;
        take("source")?;
        let frame = Frame {
            schema: SCHEMA,
            instance,
            pid,
            seq: n,
            elapsed_us,
            unix_ms,
            previous,
            thread,
            turn,
            span,
            call,
            fact: serde_json::from_value(event)?,
        };
        ensure!(frame.checksum()? == checksum, "归档凭证与已核定源记录不符");
        (w, frame)
    };
    let Fact::StreamMeasured {
        channel,
        archive: Some(r),
        collected,
        closed,
        ..
    } = frame.fact
    else {
        anyhow::bail!("该流没有独立归档");
    };
    ensure!(r.state != State::Error, "原始输出写入失败");
    let complete = r.state == State::Sealed
        && closed
        && r.bytes == collected.bytes
        && r.sha256 == collected.sha256;
    let mut out = json!({"id":id,"rev":rev,"seq":seq,"span":frame.span,"channel":channel,
        "state":r.state,"complete":complete,"bytes":r.bytes,"sourceBytes":collected.bytes,"stored":r.stored,"sha256":r.sha256});
    let mut reader =
        Reader::open(&w.dir(), &frame.instance, &r).context("归档缺失或索引校验失败")?;
    if q["cmd"] == "archive_verify" {
        reader.verify().context("归档内容校验失败")?;
        out["verified"] = json!("all_stored_bytes");
    } else {
        ensure!(q["includeRaw"] == true, "请明确确认读取未脱敏输出");
        let offset = q
            .get("offset")
            .map_or(Some(0), Value::as_u64)
            .context("无效偏移量")?;
        let limit = q
            .get("limit")
            .map_or(Some(65536), Value::as_u64)
            .filter(|n| (1..=PAGE as u64).contains(n))
            .context("每次读取 1 至 262144 字节")?;
        let bytes = reader
            .read_at(offset, limit as usize)
            .context("归档页校验失败或偏移越界")?;
        let next = offset + bytes.len() as u64;
        out["offset"] = json!(offset);
        out["next"] = json!(next);
        out["more"] = json!(next < r.bytes);
        out["verified"] = json!("selected_pages");
        out["base64"] = json!(STANDARD.encode(&bytes));
    }
    Ok(out)
}
