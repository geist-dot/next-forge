//! Admission is evaluated under the same SQLite write lock as the claim.
//! An immutable queue ticket, never the last UI edit, determines FIFO order.
use crate::{
    store::{self, Work},
    *,
};
use anyhow::Context;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

// Only new admissions advance the counter. In the queued lane at most 63 later
// tickets can pass a ready job, even at the largest priority gap (-2 to +2).
const TICKETS_PER_LEVEL: i128 = 16;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Policy {
    pub ticket: i64,
    pub priority: i64,
    pub held: bool,
    pub group: String,
    pub wait_for: String,
    pub wait_rev: u64,
    pub time_limit_ms: u64,
    pub memory_mib: u64,
    #[serde(rename = "archiveMiB")]
    pub archive_mib: u64,
}
pub fn configure(c: &Connection, w: &mut Work, q: &Value, new: bool) -> Result<()> {
    ensure!(w.status == "queued", "只能调整尚未派发的工作");
    let p = &mut w.schedule;
    if new {
        p.held = false;
        // Raw output retention always requires a new opt-in on follow.
        p.archive_mib = 0;
        p.wait_for.clear();
        p.wait_rev = 0;
        // Seed once above all legacy tickets, then ignore unrelated output volume.
        p.ticket = c.query_row(
            "INSERT INTO dispatch_counter(id,ticket) VALUES(1,(SELECT coalesce(max(seq),0)+1 FROM events))
             ON CONFLICT(id) DO UPDATE SET ticket=ticket+1 RETURNING ticket",
            [], |r| r.get(0))?;
    }
    if let Some(v) = q.get("priority") {
        p.priority = v
            .as_i64()
            .filter(|n| (-2..=2).contains(n))
            .context("优先级应在 -2 至 2 之间")?;
    }
    if let Some(v) = q.get("held") {
        p.held = v.as_bool().context("请指定暂缓状态")?;
    }
    if let Some(v) = q.get("group") {
        p.group = v.as_str().context("独占组需要文本")?.trim().to_owned();
        ensure!(p.group.len() <= 128, "独占组过长");
    }
    if let Some(v) = q.get("archiveMiB") {
        p.archive_mib = v
            .as_u64()
            .filter(|&n| n <= forge_observer::archive::MAX_MIB)
            .context("归档预算应为 0 至 16384 MiB")?;
        ensure!(
            p.archive_mib == 0 || q["retainRaw"] == true,
            "请明确确认保留未脱敏的命令输出"
        );
    }
    if let Some(v) = q.get("timeLimitMs") {
        p.time_limit_ms = v
            .as_u64()
            .filter(|n| *n == 0 || (1000..=604800000).contains(n))
            .context("运行时限为 0 或 1 秒到 7 天")?;
    }
    if let Some(v) = q.get("memoryMiB") {
        p.memory_mib = v
            .as_u64()
            .filter(|n| *n == 0 || (256..=1048576).contains(n))
            .context("内存上限为 0 或 256 至 1048576 MiB")?;
    }
    if let Some(v) = q.get("waitFor") {
        let key = v.as_str().context("等待目标需要工作编号")?;
        if key.is_empty() {
            p.wait_for.clear();
            p.wait_rev = 0;
        } else {
            let mut parent = store::load(c, key)?;
            ensure!(q["waitRev"].as_u64() == Some(parent.rev), "依赖轮次已变化");
            p.wait_for = key.into();
            p.wait_rev = parent.rev;
            let mut visited = HashSet::from([w.id.clone()]);
            loop {
                ensure!(visited.insert(parent.id.clone()), "循环等待");
                if parent.status != "queued" || parent.schedule.wait_for.is_empty() {
                    break;
                }
                parent = store::load(c, &parent.schedule.wait_for)?;
            }
        }
    }
    store::record(c, w, "dispatch.policy", json!(w.schedule))
}
fn block(
    w: &Work,
    by_id: &HashMap<&str, &Work>,
    paused: bool,
    busy: &HashSet<&str>,
) -> &'static str {
    let p = &w.schedule;
    if w.status != "queued" {
        return "";
    }
    if p.held {
        return "held";
    }
    if !p.wait_for.is_empty() {
        let Some(parent) = by_id.get(p.wait_for.as_str()) else {
            return "stale";
        };
        if parent.rev != p.wait_rev {
            return "stale";
        }
        if parent.release_rules.is_some() && parent.status == "done" {
            return "waiting";
        }
        if !matches!(&*parent.status, "done" | "released") {
            if matches!(&*parent.status, "failed" | "unknown" | "stopped") {
                return "blocked";
            }
            return "waiting";
        }
    }
    if !p.group.is_empty() && busy.contains(p.group.as_str()) {
        return "exclusive";
    }
    if paused {
        return "paused";
    }
    ""
}
fn rank(w: &Work) -> (bool, i128, i64, i64, &str) {
    let p = &w.schedule;
    let sealing = w.status == "sealing";
    let order = if sealing {
        // Preserve the existing release lane and its strict priority order.
        -i128::from(p.priority)
    } else {
        i128::from(p.ticket) - i128::from(p.priority.clamp(-2, 2)) * TICKETS_PER_LEVEL
    };
    (!sealing, order, p.ticket, w.created, &w.id)
}

fn candidates(c: &Connection) -> Result<Vec<(Work, &'static str)>> {
    let mut st = c.prepare("SELECT body FROM works WHERE status IN ('queued','sealing')")?;
    let mut rows = st.query([])?;
    let mut queue = Vec::new();
    while let Some(row) = rows.next()? {
        let w: Work = serde_json::from_str(row.get_ref(0)?.as_str()?)?;
        if matches!(w.status.as_str(), "queued" | "sealing") {
            queue.push((w, ""));
        }
    }
    if queue.is_empty() {
        return Ok(queue);
    }
    let paused = store::paused(c)?;
    let mut grouped = false;
    let mut missing = HashSet::new();
    for (w, _) in &queue {
        if w.status == "queued" && !w.schedule.held {
            grouped |= !w.schedule.group.is_empty();
            if !w.schedule.wait_for.is_empty() {
                missing.insert(w.schedule.wait_for.as_str());
            }
        }
    }
    // Reuse queued parents. A single JSON parameter avoids both per-child
    // lookups and SQLite's bound-variable limit for wide dependency sets.
    let mut by_id = HashMap::new();
    for (w, _) in &queue {
        if missing.is_empty() {
            break;
        }
        if missing.remove(w.id.as_str()) {
            by_id.insert(w.id.as_str(), w);
        }
    }
    let mut parents = Vec::new();
    if !missing.is_empty() {
        let mut st = c.prepare(
            "SELECT id,status,coalesce(json_extract(body,'$.rev'),0),json_extract(body,'$.releaseRules')
             FROM works WHERE id IN (SELECT value FROM json_each(?1))",
        )?;
        let mut rows = st.query([serde_json::to_string(&missing)?])?;
        while let Some(row) = rows.next()? {
            parents.push(Work {
                id: row.get(0)?,
                status: row.get(1)?,
                rev: row.get(2)?,
                release_rules: row
                    .get::<_, Option<String>>(3)?
                    .map(|s| serde_json::from_str(&s))
                    .transpose()?,
                ..Work::default()
            });
        }
        by_id.extend(parents.iter().map(|w| (w.id.as_str(), w)));
    }
    let mut groups = Vec::new();
    if grouped {
        let mut st = c.prepare(
            "SELECT coalesce(json_extract(body,'$.schedule.group'),'') FROM works
             WHERE status IN ('starting','running','stopping')",
        )?;
        groups = st
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<_>>()?;
    }
    let busy = groups.iter().map(String::as_str).collect();
    // Finish borrowing queued parents before writing reasons in place.
    let reasons = queue
        .iter()
        .map(|(w, _)| block(w, &by_id, paused, &busy))
        .collect::<Vec<_>>();
    for ((_, reason), blocked) in queue.iter_mut().zip(reasons) {
        *reason = blocked;
    }
    Ok(queue)
}
fn ordered(c: &Connection) -> Result<Vec<(Work, &'static str)>> {
    let mut rows = candidates(c)?;
    rows.sort_unstable_by(|(a, ar), (b, br)| {
        (!ar.is_empty(), rank(a)).cmp(&(!br.is_empty(), rank(b)))
    });
    Ok(rows)
}
pub fn next(c: &Connection) -> Result<Option<Work>> {
    Ok(candidates(c)?
        .into_iter()
        .filter(|(_, reason)| reason.is_empty())
        .map(|(w, _)| w)
        .min_by(|a, b| rank(a).cmp(&rank(b))))
}
pub fn board(c: &Connection) -> Result<Value> {
    let queue=ordered(c)?.into_iter().map(|(w,reason)|json!({"id":w.id,"rev":w.rev,"title":w.title,"schedule":w.schedule,"blocked":reason})).collect::<Vec<_>>();
    let mut query=c.prepare("SELECT body FROM works WHERE status IN ('starting','running','stopping','publishing') ORDER BY updated DESC")?;
    let running = query
        .query_map([], |r| r.get::<_, String>(0))?
        .map(|s| Ok(serde_json::from_str::<Work>(&s?)?))
        .collect::<Result<Vec<_>>>()?;
    let active=running.into_iter().filter(|w|matches!(w.status.as_str(),"starting"|"running"|"stopping"|"publishing")).map(|w|json!({"id":w.id,"rev":w.rev,"title":w.title,"instance":w.instance,"status":w.status,"elapsedMs":now()-w.run_ms,"schedule":w.schedule})).collect::<Vec<_>>();
    let mut st =
        c.prepare("SELECT work,id,rev,source FROM notes WHERE state='open' ORDER BY rowid")?;
    let inbox=st.query_map([],|r|Ok(json!({"id":r.get::<_,String>(0)?,"note":r.get::<_,String>(1)?,"rev":r.get::<_,u64>(2)?,"source":r.get::<_,String>(3)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(
        json!({"health":pressure::latest(),"queue":queue,"active":active,"inbox":inbox,"pending":guard::pending(c,None)?,"paused":store::paused(c)?}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn database() -> Result<Connection> {
        let c = Connection::open_in_memory()?;
        c.execute_batch(
            "CREATE TABLE works(id TEXT PRIMARY KEY,status TEXT,updated INTEGER,body TEXT);
             CREATE INDEX by_status ON works(status,updated);
             CREATE TABLE settings(paused INTEGER);
             INSERT INTO settings VALUES(0);
             CREATE TABLE events(seq INTEGER PRIMARY KEY,work TEXT,rev INTEGER,at INTEGER,kind TEXT,body TEXT);
             CREATE TABLE IF NOT EXISTS dispatch_counter (id INTEGER PRIMARY KEY CHECK(id=1),ticket INTEGER NOT NULL);
             CREATE TABLE notes(id TEXT,work TEXT,rev INTEGER,state TEXT,source TEXT);
             CREATE TABLE commands(work TEXT,rev INTEGER,kind TEXT);
             CREATE TABLE tool_grants(work TEXT,rev INTEGER,instance TEXT,state TEXT,expires INTEGER,info TEXT,preview TEXT);",
        )?;
        Ok(c)
    }

    fn job(id: &str, ticket: i64, priority: i64) -> Work {
        Work {
            id: id.into(),
            status: "queued".into(),
            rev: 1,
            schedule: Policy {
                ticket,
                priority,
                ..Policy::default()
            },
            ..Work::default()
        }
    }

    fn check_queue(c: &Connection, expected: &[(&str, &str)]) -> Result<()> {
        let view = board(c)?;
        let rows = view["queue"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| (w["id"].as_str().unwrap(), w["blocked"].as_str().unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(rows, expected);
        let winner = next(c)?;
        assert_eq!(
            winner.as_ref().map(|w| w.id.as_str()),
            expected
                .iter()
                .find(|(_, why)| why.is_empty())
                .map(|(id, _)| *id)
        );
        Ok(())
    }

    #[test]
    fn continuous_high_priority_arrivals_have_a_cutoff() -> Result<()> {
        let c = database()?;
        let mut low = job("low", 1, -2);
        low.guard.review_all = true;
        store::save(&c, &mut low)?;
        for gap in 1..64 {
            let mut high = job(&format!("high-{gap}"), 1 + gap, 2);
            store::save(&c, &mut high)?;
            assert_eq!(next(&c)?.unwrap().id, high.id);
            high.status = "done".into();
            store::save(&c, &mut high)?;
        }
        store::save(&c, &mut job("new", 65, 2))?;
        check_queue(&c, &[("low", ""), ("new", "")])?;
        assert!(next(&c)?.unwrap().guard.review_all);
        Ok(())
    }

    #[test]
    fn edits_keep_fifo_and_follow_gets_a_new_ticket() -> Result<()> {
        let c = database()?;
        check_queue(&c, &[])?;
        let mut first = job("z", 0, 0);
        let mut second = job("a", 0, 0);
        configure(&c, &mut first, &json!({}), true)?;
        store::save(&c, &mut first)?;
        let ticket = first.schedule.ticket;
        for _ in 0..100 {
            store::record(&c, &first, "item/agentMessage/delta", json!({}))?;
        }
        configure(&c, &mut second, &json!({}), true)?;
        store::save(&c, &mut second)?;
        assert_eq!(second.schedule.ticket, ticket + 1);
        configure(&c, &mut first, &json!({"held":true, "priority":2}), false)?;
        store::save(&c, &mut first)?;
        check_queue(&c, &[("a", ""), ("z", "held")])?;
        configure(&c, &mut first, &json!({"held":false, "priority":0}), false)?;
        store::save(&c, &mut first)?;
        assert_eq!(first.schedule.ticket, ticket);
        check_queue(&c, &[("z", ""), ("a", "")])?;
        first.rev += 1;
        configure(&c, &mut first, &json!({}), true)?;
        store::save(&c, &mut first)?;
        assert!(first.schedule.ticket > second.schedule.ticket);
        check_queue(&c, &[("a", ""), ("z", "")])
    }

    #[test]
    fn legacy_ties_use_created_then_id() -> Result<()> {
        let mut old: Work =
            serde_json::from_value(json!({"id":"z","status":"queued","created":1}))?;
        let mut later = job("a", 0, 0);
        later.created = 2;
        assert!(rank(&old) < rank(&later));
        old.created = 2;
        assert!(rank(&later) < rank(&old));
        assert!(rank(&job("old", i64::MAX - 1, -2)) < rank(&job("new", i64::MAX, -2)));
        Ok(())
    }

    #[test]
    fn dependencies_require_a_successful_pinned_revision() -> Result<()> {
        let c = database()?;
        let mut child = job("child", 1, 2);
        child.schedule.wait_for = "parent".into();
        child.schedule.wait_rev = 3;
        store::save(&c, &mut child)?;
        check_queue(&c, &[("child", "stale")])?;
        let mut parent = job("parent", 2, 0);
        parent.rev = 3;
        parent.schedule.held = true;
        store::save(&c, &mut parent)?;
        check_queue(&c, &[("child", "waiting"), ("parent", "held")])?;
        for (status, rev, reason) in [
            ("running", 3, "waiting"),
            ("failed", 3, "blocked"),
            ("unknown", 3, "blocked"),
            ("stopped", 3, "blocked"),
            ("done", 3, ""),
            ("released", 3, ""),
            ("done", 4, "stale"),
        ] {
            parent.status = status.into();
            parent.rev = rev;
            store::save(&c, &mut parent)?;
            check_queue(&c, &[("child", reason)])?;
        }
        Ok(())
    }

    #[test]
    fn frozen_parent_stays_blocked_until_signoff() -> Result<()> {
        let c = database()?;
        let mut child = job("child", 1, 0);
        child.schedule.wait_for = "parent".into();
        child.schedule.wait_rev = 1;
        store::save(&c, &mut child)?;
        let mut parent = job("parent", 2, 0);
        parent.release_rules =
            clearance::Rules::parse(&json!({"releaseRules":{"criteria":["核查合并后内容"]}}))?;
        for (status, reason) in [
            ("done", "waiting"),
            ("review", "waiting"),
            ("released", ""),
            ("review", "waiting"),
        ] {
            parent.status = status.to_string();
            store::save(&c, &mut parent)?;
            check_queue(&c, &[("child", reason)])?;
            assert_eq!(next(&c)?.is_some(), reason.is_empty());
        }
        Ok(())
    }
    #[test]
    fn exclusive_pause_and_sealing_keep_their_precedence() -> Result<()> {
        let c = database()?;
        let mut queued = job("old", 1, -2);
        queued.schedule.group = "shared".into();
        store::save(&c, &mut queued)?;
        let mut active = job("active", 100, 2);
        active.schedule.group = "shared".into();
        for status in ["starting", "running", "stopping"] {
            active.status = status.into();
            store::save(&c, &mut active)?;
            check_queue(&c, &[("old", "exclusive")])?;
        }
        c.execute("UPDATE settings SET paused=1", [])?;
        check_queue(&c, &[("old", "exclusive")])?;
        active.status = "publishing".into();
        store::save(&c, &mut active)?;
        check_queue(&c, &[("old", "paused")])?;
        let mut seal = job("seal", 200, -2);
        seal.status = "sealing".into();
        store::save(&c, &mut seal)?;
        check_queue(&c, &[("seal", ""), ("old", "paused")])?;
        c.execute("UPDATE settings SET paused=0", [])?;
        check_queue(&c, &[("seal", ""), ("old", "")])
    }

    #[test]
    fn wide_and_shared_dependencies() -> Result<()> {
        let c = database()?;
        for i in 0..1024 {
            let mut parent = job(&format!("p{i}"), 0, 0);
            parent.status = "done".into();
            store::save(&c, &mut parent)?;
            let mut child = job(&format!("c{i}"), i + 1, 0);
            child.schedule.wait_for = parent.id;
            child.schedule.wait_rev = 1;
            store::save(&c, &mut child)?;
        }
        let mut other = job("other", 0, 2);
        other.schedule.wait_for = "p0".into();
        other.schedule.wait_rev = 2;
        store::save(&c, &mut other)?;
        let rows = ordered(&c)?;
        assert_eq!(rows.len(), 1025);
        assert!(rows[..1024].iter().all(|(_, reason)| reason.is_empty()));
        assert_eq!(rows[1024].1, "stale");
        assert_eq!(next(&c)?.unwrap().id, "c0");
        Ok(())
    }
}
