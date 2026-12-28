//! Read-only joins from the transaction snapshot. A matching input part proves the
//! bytes and role of a local request, never model comprehension or authorship.
use crate::{
    store::{self, Work},
    *,
};
use anyhow::Context as _;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::{BTreeMap, HashMap, HashSet};

pub fn documents(c: &Connection, w: &Work) -> Result<Vec<Value>> {
    let mut seen = HashSet::new();
    let mut refs = Vec::new();
    for n in &w.references {
        ensure!(seen.insert(n), "复审编号重复");
        let (path, digest, rev): (String, String, u64) = c
            .query_row(
                "SELECT path,digest,rev FROM notes WHERE work=? AND id=? AND state='adopt'",
                params![w.id, n],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .context("复审未采纳或属于其他工作")?;
        ensure!(hash(fs::read(&path)?) == digest, "复审原件已变化");
        refs.push(json!({"note":n,"path":path,"sha256":digest,"rev":rev}));
    }
    Ok(refs)
}
pub fn delivery(c: &Connection, n: &str) -> Result<Value> {
    Ok(c.query_row("SELECT c.op,c.state,c.rev FROM document_commands d JOIN commands c ON c.op=d.op WHERE d.note=?",[n],
        |r|Ok(json!({"op":r.get::<_,String>(0)?,"state":r.get::<_,String>(1)?,"rev":r.get::<_,u64>(2)?}))).optional()?.unwrap_or_default())
}
pub fn claim_control(w: &Work, op: &str, value: &str) -> Result<bool> {
    store::tx(|c| {
        let mut cur = store::load(c, &w.id)?;
        ensure!(
            cur.instance == w.instance && cur.rev == w.rev && cur.turn == w.turn,
            "控制代次已改变"
        );
        let Some(kind)=c.query_row("SELECT kind FROM commands WHERE op=? AND work=? AND rev=? AND state='pending' AND value=? AND ((kind='steer' AND turn=?) OR (kind='cancel' AND (turn='' OR turn=?)))",params![op,w.id,w.rev,value,w.turn,w.turn],|r|r.get::<_,String>(0)).optional()? else { return Ok(false); };
        if cur.status != "running" {
            return Ok(false);
        }
        if kind == "steer"
            && c.query_row(
                "SELECT EXISTS(SELECT 1 FROM commands WHERE work=? AND rev=? AND kind='cancel')",
                params![w.id, w.rev],
                |r| r.get::<_, bool>(0),
            )?
        {
            c.execute(
                "UPDATE commands SET state='expired' WHERE op=? AND state='pending'",
                [op],
            )?;
            store::record(
                c,
                w,
                "control.expired",
                json!({"op":op,"reason":"本轮已请求中断"}),
            )?;
            return Ok(false);
        }
        let doc=c.query_row("SELECT n.id,n.path,n.digest,n.state,d.basis FROM document_commands d JOIN notes n ON d.note=n.id WHERE d.op=? AND n.work=?",params![op,w.id],
            |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?))).optional()?;
        let mut note = Value::Null;
        if let Some((n, p, h, s, b)) = doc {
            if s != "adopt" || b != store::basis(&cur) || !fs::read(&p).is_ok_and(|v| hash(v) == h)
            {
                c.execute(
                    "UPDATE commands SET state='expired' WHERE op=? AND state='pending'",
                    [op],
                )?;
                store::record(
                    c,
                    w,
                    "control.expired",
                    json!({"op":op,"note":n,"reason":"文档或依据已改变"}),
                )?;
                return Ok(false);
            }
            note = json!(n);
        }
        let changed=c.execute("UPDATE commands SET state='sending' WHERE op=? AND work=? AND rev=? AND state='pending'",params![op,w.id,w.rev])?;
        if changed == 1 && kind == "cancel" {
            cur.status = "stopping".into();
            store::save(c, &mut cur)?;
            store::record(c, w, "control.interrupting", json!({"op":op,"turn":w.turn}))?;
        } else if changed == 1 {
            store::record(
                c,
                w,
                "control.sending",
                json!({"op":op,"turn":w.turn,"note":note,"inputSha256":hash(value),"at":now()}),
            )?;
        }
        Ok(changed == 1)
    })
}
pub fn controls(c: &Connection, q: &Value) -> Result<Value> {
    let items = q["items"]
        .as_array()
        .filter(|list| (1..=128).contains(&list.len()))
        .context("请提供 1 至 128 项工作编号与操作号")?;
    let mut statement =
        c.prepare_cached("SELECT rev,turn,kind,state FROM commands WHERE op=? AND work=?")?;
    let mut output = Vec::with_capacity(items.len());
    for item in items {
        let id = text(item, "id");
        let op = text(item, "op");
        output.push(
            statement
                .query_row(params![op, id], |r| {
                    Ok(json!({
                        "id":id,"op":op,"rev":r.get::<_,u64>(0)?,"turn":r.get::<_,String>(1)?,
                        "kind":r.get::<_,String>(2)?,"state":r.get::<_,String>(3)?
                    }))
                })
                .context("工作与操作号不匹配")?,
        );
    }
    Ok(json!({"items":output}))
}
pub fn control(c: &Connection, q: &Value) -> Result<Value> {
    let op = text(q, "op");
    let id = text(q, "id");
    let mut v:Value=c.query_row("SELECT rev,turn,kind,state FROM commands WHERE op=? AND work=?",params![op,id],|r|
        Ok(json!({"op":op,"rev":r.get::<_,u64>(0)?,"turn":r.get::<_,String>(1)?,"kind":r.get::<_,String>(2)?,"state":r.get::<_,String>(3)?}))).context("该工作没有此控制操作")?;
    if q["stateOnly"] == true || v["kind"] == "cancel" {
        v["input"] = Value::Null;
        return Ok(v);
    }
    let view = calls::snapshot(c, &json!({"id":id,"rev":v["rev"]}))?;
    v["input"] = view["inputs"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|e| e["op"] == op)
        .cloned()
        .unwrap_or_default();
    Ok(v)
}

#[derive(Default, Clone)]
struct Page {
    parts: Vec<Value>,
    total: Option<u64>,
    broken: bool,
    events: Vec<i64>,
}
impl Page {
    fn push(&mut self, seq: i64, v: &Value) {
        let total = v["total"].as_u64();
        if self.events.is_empty() {
            self.total = total;
        }
        self.broken |= self.events.last().is_some_and(|last| *last >= seq)
            || self.total != total
            || v["offset"].as_u64() != Some(self.parts.len() as u64);
        self.events.push(seq);
        let (Some(total), Some(entries)) = (total, v["entries"].as_array()) else {
            self.broken = true;
            return;
        };
        // The producer emits one empty page for zero parts, and at most 500
        // parts in pages of up to 20. Never size an allocation from total.
        self.broken |= entries.len() > 20
            || self.parts.len() + entries.len() > 500
            || (self.parts.len() + entries.len()) as u64 > total
            || (entries.is_empty() && (total != 0 || self.events.len() != 1));
        if !self.broken {
            self.parts.extend(entries.iter().cloned());
        }
    }

    // A prefix cannot rule out conflicting positions or roles on a later page.
    fn index(&self, r: &Value) -> Option<HashMap<&str, Vec<&Value>>> {
        if self.broken
            || self.total? != self.parts.len() as u64
            || *self.events.first()? <= r["seq"].as_i64()?
            || (!r["parsed"].is_null() && r["parsed"] != true)
        {
            return None;
        }
        let limit = match r.get("items") {
            None | Some(Value::Null) => u64::MAX, // Older snapshots lack request_shape.
            Some(n) => n.as_u64()?,
        };
        let mut index = HashMap::<&str, Vec<&Value>>::new();
        let mut last = None;
        for entry in &self.parts {
            let item = entry["item"].as_u64()?;
            let part = entry["part"].as_u64()?;
            let role = text(entry, "role");
            let digest = text(entry, "sha256");
            let valid = match role {
                "instructions" => (item, part) == (0, 0),
                "developer" | "user" => item > 0 && item <= limit && part > 0,
                _ => false,
            };
            if !valid || digest.trim().is_empty() {
                return None;
            }
            if let Some((i, j, previous_role)) = last
                && ((item, part) <= (i, j) || (item == i && role != previous_role))
            {
                return None;
            }
            last = Some((item, part, role));
            index.entry(digest).or_default().push(entry);
        }
        Some(index)
    }
}

struct Evidence<'a> {
    request: &'a Value,
    epoch: usize,
    origins: Vec<Option<u64>>,
}
impl Evidence<'_> {
    fn links_to(&self, r: &Value, epoch: usize) -> bool {
        let parent = self.request;
        let previous = text(r, "previous");
        // calls::link resolves previousRequest within this revision. Check
        // chronology too: streamed responses can finish out of request order.
        let legacy = parent.get("response").is_none()
            && parent.get("responseHash").is_none()
            && parent.get("responseEvent").is_none();
        self.epoch == epoch
            && !previous.trim().is_empty()
            && parent["seq"].as_i64() < r["seq"].as_i64()
            && parent["idConflict"] != true
            && parent["streamOpened"] != false
            && (legacy || (parent["response"] == "completed" && parent["responseHash"] == previous))
            && parent.get("responseEvent").is_none_or(|e| {
                parent["seq"].as_i64() < e.as_i64() && e.as_i64() < r["seq"].as_i64()
            })
    }
}

#[derive(Default, Clone)]
pub(crate) struct Context {
    expected: Vec<Value>,
    pages: HashMap<u64, Page>,
    boundaries: Vec<(i64, Option<u64>)>,
}
impl Context {
    pub fn push(&mut self, seq: i64, k: &str, v: &Value) {
        match k {
            "context.prepared" => {
                if v["method"] == "thread/resume" {
                    self.boundaries.push((seq, None));
                }
                for (kind, role, digest) in [
                    ("profile", "developer", "developerSha256"),
                    ("task", "user", "inputSha256"),
                ] {
                    self.expected.push(json!({
                        "kind":kind, "role":role, "sha256":v[digest], "seq":seq,
                        "documents":if kind=="task"{v["references"].clone()}else{Value::Null}
                    }));
                }
                // Keep the first two slots stable for old evidence consumers.
                if let Some(digest) = v.get("baseSha256") {
                    self.expected.push(json!({
                        "kind":"goal","role":"developer","sha256":digest,"seq":seq
                    }));
                }
                if let Some(digest) = v.get("libraryBaseSha256") {
                    self.expected.push(json!({
                        "kind":"libraryBase","role":"developer","sha256":digest,"seq":seq
                    }));
                }
            }
            "control.sending" => self.expected.push(json!({
                "kind":"steer", "role":"user", "op":v["op"], "note":v["note"],
                "sha256":v["inputSha256"], "seq":seq, "at":v["at"]
            })),
            "core.context_index" => {
                if let Some(n) = v["request"].as_u64().filter(|&n| n > 0) {
                    self.pages.entry(n).or_default().push(seq, v);
                }
            }
            "item/started" | "item/completed" if v["payload"]["type"] == "contextCompaction" => {
                self.boundaries.push((seq, v["captured"].as_u64()));
            }
            "thread/compacted" | "core.gap" => self.boundaries.push((seq, v["captured"].as_u64())),
            _ => {}
        }
    }
    pub fn join(self, requests: &mut BTreeMap<u64, Value>) -> Vec<Value> {
        let mut rows = self.expected;
        let mut hits = vec![Vec::new(); rows.len()];
        let mut preexisting = vec![false; rows.len()];
        let mut seen = HashMap::<u64, Evidence<'_>>::new();
        for (&n, r) in requests {
            let p = self.pages.get(&n);
            let index = p.and_then(|p| p.index(r));
            let complete = index.is_some();
            let seq = r["seq"].as_i64();
            let time = r["sourceTime"].as_u64();
            // Public events and core records may be committed in separate batches.
            let epoch = self
                .boundaries
                .iter()
                .filter(|(event, captured)| match (captured, time) {
                    (Some(at), Some(t)) => *at <= t,
                    _ => Some(*event) < seq,
                })
                .count();
            let previous = r["previousRequest"]
                .as_u64()
                .and_then(|id| seen.get(&id))
                .filter(|e| complete && e.links_to(r, epoch));
            let full = epoch == 0
                && r.get("previous").is_some_and(Value::is_null)
                && r["previousRequest"].is_null();
            let eligible = |spec: &Value| {
                spec["seq"].as_i64() < seq
                    && (spec["at"].is_null()
                        || spec["at"].as_u64().is_some_and(|at| Some(at) <= time))
            };
            // Count only intents that existed when this request was encoded.
            let mut counts = HashMap::new();
            for spec in rows.iter().filter(|s| eligible(s)) {
                *counts
                    .entry((text(spec, "role"), text(spec, "sha256")))
                    .or_insert(0usize) += 1;
            }
            let mut refs = vec![None; rows.len()];
            let mut items = Vec::new();
            let mut review = !complete;
            for (i, spec) in rows.iter().enumerate() {
                let role = text(spec, "role");
                let digest = text(spec, "sha256");
                let parts = index
                    .as_ref()
                    .and_then(|m| m.get(digest))
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                if !eligible(spec) {
                    // A later replay of old text cannot prove a new steer.
                    preexisting[i] |= parts.iter().any(|p| p["role"] == role);
                    continue;
                }
                let mut positions = Vec::new();
                for part in parts {
                    let actual = text(part, "role");
                    if actual == role {
                        positions.push([&part["item"], &part["part"]]);
                    } else if !counts.contains_key(&(actual, digest)) {
                        review = true;
                    }
                }
                let prior = previous.and_then(|e| e.origins[i]);
                let state = if !complete || digest.trim().is_empty() {
                    "unknown"
                } else if !parts.is_empty() && positions.is_empty() {
                    "role_mismatch"
                } else if !positions.is_empty() && (preexisting[i] || counts[&(role, digest)] > 1) {
                    // Positions have no command id. Even repeated text cannot
                    // tell us which of two same-role intentions was sent.
                    positions.clear();
                    "unknown"
                } else if spec["kind"] == "goal" && positions.len() > 1 {
                    "duplicate"
                } else if spec["kind"] == "goal" && !positions.is_empty() && p
                    .and_then(|page| page.parts.iter().find(|entry| entry["bytes"] != 0))
                    .is_none_or(|first| first["role"] != role || first["sha256"] != digest)
                {
                    // Context indexes enumerate instruction/user/developer text.
                    // Structured tool declarations are deliberately not counted.
                    "not_first"
                } else if !positions.is_empty() {
                    refs[i] = Some(n);
                    hits[i].push(n);
                    "encoded"
                } else if prior.is_some() {
                    refs[i] = prior;
                    "referenced"
                } else if !full && previous.is_none() {
                    "unknown"
                } else if spec["kind"] == "steer" && hits[i].is_empty() {
                    "pending"
                } else if full {
                    "not_found"
                } else {
                    "unknown"
                };
                let prior = prior.filter(|_| refs[i].is_some());
                items.push(json!({
                    "kind":spec["kind"], "seq":spec["seq"], "state":state,
                    "prior":prior, "positions":positions
                }));
                review |= matches!(
                    state,
                    "role_mismatch" | "not_found" | "unknown" | "duplicate" | "not_first"
                );
            }
            if review {
                r["needsReview"] = json!(true);
            }
            r["context"] = json!({
                "complete":complete, "total":p.and_then(|p|p.total),
                "events":p.map(|p|&p.events), "items":items
            });
            if complete {
                seen.insert(
                    n,
                    Evidence {
                        request: r,
                        epoch,
                        origins: refs,
                    },
                );
            }
        }
        for (row, matches) in rows.iter_mut().zip(hits) {
            row["matches"] = json!(matches);
        }
        rows
    }
}
pub fn briefing(c: &Connection, q: &Value) -> Result<Value> {
    let w = store::load(c, text(q, "id"))?;
    let data = calls::snapshot(c, q)?;
    let rev = data["rev"].as_u64().unwrap();
    let after = q["after"].as_i64().unwrap_or(0);
    let mut st=c.prepare("SELECT seq,kind FROM events WHERE work=? AND rev=? AND seq>? AND (kind IN ('plan.published','turn/plan/updated','turn.accepted','thread.bound','turn.recovered','control.receipt','control.expired','control.unconfirmed','advice.received','advice.decided','files.measured','work.end','work.error','work.checked','release.staged','release.revoked','release.ready','release.combined','deployment.started','deployment.finished','guard.request','guard.voted','guard.decision','guard.closed','core.generation_slot','core.gap','files.watch_gap','process.limit','context.prepared','work.follow') OR (kind='item/completed' AND json_extract(body,'$.payload.type') IN ('plan','agentMessage'))) ORDER BY seq LIMIT 51")?;
    let mut facts = st
        .query_map(params![w.id, rev, after], |r| {
            Ok(json!({"seq":r.get::<_,i64>(0)?,"kind":r.get::<_,String>(1)?}))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let more = facts.len() > 50;
    facts.truncate(50);
    let cursor = if more {
        facts.last().unwrap()["seq"].clone()
    } else {
        data["cursor"].clone()
    };
    let calls = data["calls"].as_array().unwrap();
    let reqs = data["requests"].as_array().unwrap();
    let issues = calls
        .iter()
        .filter(|x| x["needsReview"] == true)
        .map(|x| x["span"].clone())
        .collect::<Vec<_>>();
    let missing = reqs
        .iter()
        .filter(|x| x["needsReview"] == true)
        .map(|x| x["source"].clone())
        .collect::<Vec<_>>();
    let open: u64 = c.query_row(
        "SELECT count(*) FROM notes WHERE work=? AND rev=? AND state='open'",
        params![w.id, rev],
        |r| r.get(0),
    )?;
    let mut artifacts=c.prepare("SELECT seq,kind,body FROM events WHERE work=? AND rev=? AND kind IN ('release.ready','release.combined') ORDER BY seq")?;
    let artifacts=artifacts.query_map(params![w.id,rev],|r|Ok(json!({"seq":r.get::<_,i64>(0)?,"kind":r.get::<_,String>(1)?,"digest":serde_json::from_str::<Value>(&r.get::<_,String>(2)?).unwrap_or_default()["digest"]})))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(
        json!({"rev":rev,"current":rev==w.rev,"reviewToken":if rev==w.rev{Some(w.review_token())}else{None},"cursor":cursor,"more":more,"events":facts,
        "usage":data["usage"],"status":if rev==w.rev{Some(&w.status)}else{None},"source":data["source"]["state"],"issues":data["issues"],
        "calls":calls.len(),"attention":issues,"requestAttention":missing,"requests":reqs.len(),
        "completedResponses":reqs.iter().filter(|r|r["response"]=="completed").count(),
        "inputs":data["inputs"].as_array().into_iter().flatten().map(|x|json!({"kind":x["kind"],"seq":x["seq"],"matches":x["matches"]})).collect::<Vec<_>>(),
        "directory":data["directory"]["status"],"changes":data["round"]["changed"],"withoutPatch":data["round"]["withoutPatch"],"openReviews":open,"deliveries":artifacts,"staged":if rev==w.rev{w.candidate_seq}else{0},"approval":if rev==w.rev{w.approval_seq}else{0}}),
    )
}

/// Keep the acceptance of this revision separate from a subsequent release,
/// its failures, and any later revision of the same work.
pub fn acceptance(c: &Connection, q: &Value) -> Result<Value> {
    let op = text(q, "op").trim();
    let body: String = c
        .query_row("SELECT body FROM ops WHERE id=?", [op], |r| r.get(0))
        .context("没有此操作")?;
    let ticket: Value = serde_json::from_str(&body)?;
    ensure!(
        matches!(text(&ticket, "cmd"), "new" | "follow"),
        "不是受理操作"
    );
    let id = text(&ticket, "id");
    ensure!(
        text(q, "id").is_empty() || text(q, "id") == id,
        "操作不属于该工作"
    );
    let rev = ticket["rev"].as_u64().context("受理收据缺少轮次")?;
    let w = store::load(c, id)?;
    let mut view = json!({"op":op,"id":id,"rev":rev,"current":w.rev==rev,"at":ticket["at"],"phase":"queued",
        "thread":null,"turn":null,"acknowledged":false,"recovered":false,"outcome":null,"checked":false});
    let mut milestones = Vec::new();
    let mut query=c.prepare("SELECT seq,kind,body FROM events WHERE work=? AND rev=? AND kind IN ('thread.bound','turn.dispatch','turn.accepted','turn.recovered','work.end','work.error','control.cancelled','work.checked') ORDER BY seq")?;
    let mut rows = query.query(params![id, rev])?;
    while let Some(row) = rows.next()? {
        let k: String = row.get(1)?;
        let v: Value = serde_json::from_str(&row.get::<_, String>(2)?)?;
        match k.as_str() {
            "thread.bound" => {
                view["thread"] = v["thread"].clone();
                view["phase"] = json!("bound");
            }
            "turn.dispatch" => view["phase"] = json!("dispatch_intent"),
            "turn.accepted" | "turn.recovered" => {
                let ack = k == "turn.accepted";
                view["turn"] = v["turn"].clone();
                view["phase"] = json!(if ack { "accepted" } else { "recovered" });
                view[if ack { "acknowledged" } else { "recovered" }] = json!(true);
            }
            "control.cancelled" => view["outcome"] = json!("stopped"),
            "work.end" | "work.error" if view["outcome"].is_null() => {
                view["outcome"] = v["status"].clone()
            }
            "work.checked" => view["checked"] = json!(true),
            _ => continue,
        }
        milestones.push(json!({"seq":row.get::<_,i64>(0)?,"kind":k}));
    }
    view["milestones"] = json!(milestones);
    Ok(view)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prepared() -> Context {
        let mut c = Context::default();
        c.push(
            1,
            "context.prepared",
            &json!({"developerSha256":"a","inputSha256":"b"}),
        );
        c
    }
    fn part(role: &str, digest: &str, item: u64, part: u64) -> Value {
        json!({"role":role,"sha256":digest,"item":item,"part":part})
    }
    fn index(c: &mut Context, seq: i64, request: u64, entries: &[Value]) {
        c.push(
            seq,
            "core.context_index",
            &json!({"request":request,"total":entries.len(),"offset":0,"entries":entries}),
        );
    }

    #[test]
    fn goal_needs_one_first_developer_entry_and_keeps_legacy_slots() {
        let goal = part("developer", "g", 2, 1);
        let profile = part("developer", "a", 3, 1);
        let task = part("user", "b", 4, 1);
        for (entries, expected) in [
            (vec![goal.clone(), profile.clone(), task.clone()], "encoded"),
            (vec![profile.clone(), task.clone()], "not_found"),
            (vec![part("user", "g", 1, 1), profile.clone(), task.clone()], "role_mismatch"),
            (vec![part("developer", "a", 1, 1), goal.clone(), task.clone()], "not_first"),
            (vec![part("developer", "g", 1, 1), goal.clone(), profile.clone(), task.clone()], "duplicate"),
        ] {
            let mut c = Context::default();
            c.push(1, "context.prepared", &json!({
                "baseSha256":"g", "developerSha256":"a", "inputSha256":"b"
            }));
            index(&mut c, 3, 2, &entries);
            index(&mut c, 5, 4, &[]);
            let mut requests = BTreeMap::from([
                (2, json!({"seq":2,"previous":null})),
                (4, json!({"seq":4,"previous":"r","previousRequest":2})),
            ]);
            let inputs = c.join(&mut requests);
            assert_eq!(inputs[0]["kind"], "profile");
            assert_eq!(inputs[1]["kind"], "task");
            assert_eq!(inputs[2]["kind"], "goal");
            assert_eq!(requests[&2]["context"]["items"][2]["state"], expected);
            if expected == "encoded" {
                assert_eq!(inputs[2]["matches"], json!([2]));
                assert_eq!(requests[&4]["context"]["items"][2]["state"], "referenced");
            } else {
                assert_eq!(inputs[2]["matches"], json!([]));
                assert_eq!(requests[&2]["needsReview"], true);
                assert_eq!(requests[&4]["context"]["items"][2]["state"], "unknown");
            }
        }
    }

    #[test]
    fn roles_and_positions_are_required_before_linking_an_incremental_request() {
        let mut c = prepared();
        c.push(4,"core.context_index",&json!({"request":2,"total":2,"offset":0,"entries":[{"role":"user","sha256":"a","item":1,"part":2},{"role":"user","sha256":"b","item":3,"part":1}]}));
        c.push(
            6,
            "core.context_index",
            &json!({"request":5,"total":0,"offset":0,"entries":[]}),
        );
        let mut r = BTreeMap::from([
            (2, json!({"seq":2})),
            (5, json!({"seq":5,"previousRequest":2,"previous":"h"})),
        ]);
        let inputs = c.join(&mut r);
        assert_eq!(inputs[0]["matches"], json!([]));
        assert_eq!(inputs[1]["matches"], json!([2]));
        assert_eq!(r[&2]["context"]["items"][0]["state"], "role_mismatch");
        assert_eq!(r[&2]["context"]["items"][1]["positions"], json!([[3, 1]]));
        assert_eq!(r[&5]["context"]["items"][0]["state"], "unknown");
        assert_eq!(r[&5]["context"]["items"][1]["state"], "referenced");
    }
    #[test]
    fn a_broken_index_is_not_evidence_of_omission() {
        let mut c = prepared();
        c.push(
            4,
            "core.context_index",
            &json!({"request":2,"total":3,"offset":2,"entries":[{"role":"user","sha256":"b"}]}),
        );
        let mut r = BTreeMap::from([(2, json!({"seq":2}))]);
        let inputs = c.join(&mut r);
        assert_eq!(inputs[1]["matches"], json!([]));
        assert_eq!(r[&2]["context"]["complete"], false);
        assert_eq!(r[&2]["context"]["items"][1]["state"], "unknown");
    }

    #[test]
    fn a_live_prefix_proves_neither_a_match_nor_a_role_mismatch() {
        let mut c = prepared();
        c.push(
            3,
            "core.context_index",
            &json!({"request":2,"offset":0,"total":3,
            "entries":[part("instructions","a",0,0),part("user","b",1,1)]}),
        );
        let request = json!({"seq":2,"items":3,"previous":null});
        let mut r = BTreeMap::from([(2, request.clone())]);
        let inputs = c.clone().join(&mut r);
        assert_eq!(r[&2]["context"]["complete"], false);
        assert_eq!(r[&2]["needsReview"], true);
        for (i, input) in inputs.iter().enumerate() {
            assert_eq!(input["matches"], json!([]));
            assert_eq!(r[&2]["context"]["items"][i]["state"], "unknown");
            assert_eq!(r[&2]["context"]["items"][i]["positions"], json!([]));
        }
        c.push(
            4,
            "core.context_index",
            &json!({"request":2,"offset":2,"total":3,
            "entries":[part("developer","a",3,2)]}),
        );
        let mut r = BTreeMap::from([(2, request)]);
        let inputs = c.join(&mut r);
        assert!(inputs.iter().all(|v| v["matches"] == json!([2])));
        assert_eq!(r[&2]["context"]["complete"], true);
        assert_eq!(r[&2]["context"]["events"], json!([3, 4]));
        assert_eq!(r[&2]["context"]["items"][0]["positions"], json!([[3, 2]]));
        assert_eq!(r[&2]["needsReview"], true); // Extra copy in instructions.
    }

    #[test]
    fn malformed_or_repeated_pages_do_not_form_an_empty_or_complete_index() {
        let empty = json!({"request":2,"offset":0,"total":0,"entries":[]});
        let first = json!({"request":2,"offset":0,"total":2,"entries":[part("user","b",1,1)]});
        for pages in [
            vec![json!({"request":2,"offset":0,"entries":[]})],
            vec![json!({"request":2,"offset":0,"total":0})],
            vec![json!({"request":2,"offset":0,"total":0,"entries":{}})],
            vec![empty.clone(), empty],
            vec![first.clone(), first.clone()],
            vec![
                first.clone(),
                json!({"request":2,"offset":1,"total":1,"entries":[]}),
            ],
            vec![
                first,
                json!({"request":2,"offset":1,"total":2,"entries":[part("developer","a",1,1)]}),
            ],
        ] {
            let mut c = prepared();
            for (i, page) in pages.iter().enumerate() {
                c.push(3 + i as i64, "core.context_index", page);
            }
            let mut r = BTreeMap::from([(2, json!({"seq":2,"previous":null}))]);
            let inputs = c.join(&mut r);
            assert_eq!(r[&2]["context"]["complete"], false, "{pages:?}");
            assert_eq!(r[&2]["context"]["items"][1]["state"], "unknown");
            assert_eq!(inputs[1]["matches"], json!([]));
        }
    }

    #[test]
    fn invalid_positions_or_roles_invalidate_the_whole_request() {
        for bad in [
            json!({"role":"user","sha256":"b","item":1}),
            json!({"role":"user","sha256":"b","item":-1,"part":1}),
            json!({"role":"user","sha256":"b","item":1,"part":"2"}),
            part("user", "b", 0, 0),
            part("user", "b", 2, 0),
            part("user", "b", 3, 1),
            part("user", "b", 1, 1),
            part("user", "b", 1, 2),
            part("developer", "a", 1, 3),
            part("instructions", "a", 2, 1),
            part("assistant", "b", 2, 1),
            part("user", "", 2, 1),
        ] {
            let mut c = prepared();
            index(&mut c, 3, 2, &[part("user", "b", 1, 2), bad.clone()]);
            let mut r = BTreeMap::from([(2, json!({"seq":2,"items":2,"previous":null}))]);
            let inputs = c.join(&mut r);
            assert_eq!(r[&2]["context"]["complete"], false, "{bad}");
            assert_eq!(r[&2]["context"]["items"][1]["state"], "unknown");
            assert_eq!(inputs[1]["matches"], json!([]));
        }
    }

    #[test]
    fn equal_text_is_separated_by_role_but_not_attributed_to_competing_intents() {
        let mut c = Context::default();
        c.push(
            1,
            "context.prepared",
            &json!({"developerSha256":"x","inputSha256":"x"}),
        );
        c.push(
            2,
            "control.sending",
            &json!({"op":"one","inputSha256":"x","at":30}),
        );
        let same = [part("developer", "x", 1, 1), part("user", "x", 2, 1)];
        index(&mut c, 4, 3, &same);
        index(&mut c, 6, 5, &same);
        c.push(
            7,
            "control.sending",
            &json!({"op":"two","inputSha256":"x","at":45}),
        );
        index(
            &mut c,
            9,
            8,
            &[part("user", "x", 1, 1), part("user", "x", 2, 1)],
        );
        let mut r = BTreeMap::from([
            (
                3,
                json!({"seq":3,"sourceTime":20,"previous":null,"needsReview":false}),
            ),
            (5, json!({"seq":5,"sourceTime":40,"previous":null})),
            (8, json!({"seq":8,"sourceTime":50,"previous":null})),
        ]);
        let inputs = c.join(&mut r);
        assert_eq!(inputs[0]["matches"], json!([3, 5]));
        assert_eq!(inputs[1]["matches"], json!([3]));
        assert_eq!(inputs[2]["matches"], json!([]));
        assert_eq!(inputs[3]["matches"], json!([]));
        assert_eq!(r[&3]["needsReview"], false);
        assert_eq!(r[&3]["context"]["items"].as_array().unwrap().len(), 2);
        for n in [5, 8] {
            assert_eq!(r[&n]["needsReview"], true);
            for item in &r[&n]["context"]["items"].as_array().unwrap()[1..] {
                assert_eq!(item["state"], "unknown");
                assert_eq!(item["positions"], json!([]));
            }
        }
    }

    #[test]
    fn replaying_older_text_cannot_confirm_a_new_steer() {
        let mut c = prepared();
        let old = part("user", "old", 1, 1);
        index(&mut c, 3, 2, std::slice::from_ref(&old));
        c.push(
            4,
            "control.sending",
            &json!({"op":"one","inputSha256":"old"}),
        );
        c.push(
            5,
            "control.sending",
            &json!({"op":"two","inputSha256":"new"}),
        );
        index(&mut c, 7, 6, &[old, part("user", "new", 2, 1)]);
        let mut r = BTreeMap::from([
            (2, json!({"seq":2,"previous":null})),
            (6, json!({"seq":6,"previous":null})),
        ]);
        let inputs = c.join(&mut r);
        assert_eq!(inputs[2]["matches"], json!([]));
        assert_eq!(inputs[3]["matches"], json!([6]));
        assert_eq!(r[&6]["context"]["items"][2]["state"], "unknown");
        assert_eq!(r[&6]["context"]["items"][3]["state"], "encoded");
    }

    #[test]
    fn absence_requires_a_known_full_request_and_a_known_digest() {
        let mut c = Context::default();
        c.push(1, "context.prepared", &json!({"inputSha256":"b"}));
        c.push(2, "control.sending", &json!({"op":"one","inputSha256":"s"}));
        index(&mut c, 4, 3, &[]);
        index(&mut c, 6, 5, &[]);
        let mut r = BTreeMap::from([
            (3, json!({"seq":3,"previous":null,"items":0})),
            (5, json!({"seq":5})),
        ]);
        c.join(&mut r);
        assert_eq!(r[&3]["context"]["complete"], true);
        assert_eq!(r[&3]["context"]["items"][0]["state"], "unknown");
        assert_eq!(r[&3]["context"]["items"][1]["state"], "not_found");
        assert_eq!(r[&3]["context"]["items"][2]["state"], "pending");
        assert_eq!(r[&5]["context"]["items"][1]["state"], "unknown");
    }

    #[test]
    fn only_an_unbroken_reference_chain_carries_the_original_request() {
        let mut c = prepared();
        index(&mut c, 3, 2, &[part("user", "b", 1, 1)]);
        let mut r = BTreeMap::from([(2, json!({"seq":2}))]);
        for (n, parent) in [(4, 2), (6, 4), (8, 2), (10, 8), (12, 2), (14, 12)] {
            r.insert(n, json!({"seq":n,"previousRequest":parent,"previous":"h"}));
            match n {
                4 => {} // No index, even though the parent is known.
                12 => index(&mut c, 13, n, &[part("instructions", "b", 0, 0)]),
                _ => index(&mut c, n as i64 + 1, n, &[]),
            }
        }
        let inputs = c.join(&mut r);
        assert_eq!(inputs[1]["matches"], json!([2]));
        for n in [4, 6, 14] {
            assert_eq!(r[&n]["context"]["items"][1]["state"], "unknown");
            assert!(r[&n]["context"]["items"][1]["prior"].is_null());
        }
        for n in [8, 10] {
            assert_eq!(r[&n]["context"]["items"][1]["state"], "referenced");
            assert_eq!(r[&n]["context"]["items"][1]["prior"], 2);
        }
        assert_eq!(r[&12]["context"]["items"][1]["state"], "role_mismatch");
        assert!(r[&12]["context"]["items"][1]["prior"].is_null());
        assert_eq!(r[&12]["needsReview"], true);
    }

    #[test]
    fn a_reference_must_be_resolved_and_causally_possible() {
        let mut c = prepared();
        index(&mut c, 21, 2, &[part("user", "b", 1, 1)]);
        for n in [4, 6, 8, 10, 12, 14] {
            index(&mut c, 10 * n + 1, n as u64, &[]);
        }
        let mut r = BTreeMap::from([
            (
                2,
                json!({"seq":20,"response":"completed","responseHash":"h","responseEvent":45}),
            ),
            (4, json!({"seq":40,"previous":"h","previousRequest":2})),
            (6, json!({"seq":60,"previous":"old"})),
            (8, json!({"seq":80,"previous":"other","previousRequest":2})),
            (10, json!({"seq":100,"previousRequest":2})),
            (
                12,
                json!({"seq":120,"previous":"h","previousRequest":2,"parsed":false}),
            ),
            (14, json!({"seq":140,"previous":"h","previousRequest":2})),
        ]);
        c.join(&mut r);
        for n in [4, 6, 8, 10, 12] {
            assert_eq!(r[&n]["context"]["items"][1]["state"], "unknown");
            assert!(r[&n]["context"]["items"][1]["prior"].is_null());
        }
        assert_eq!(r[&14]["context"]["items"][1]["prior"], 2);
    }

    #[test]
    fn resume_and_source_gaps_do_not_prove_missing_history() {
        let mut c = Context::default();
        c.push(
            1,
            "context.prepared",
            &json!({"method":"thread/resume","developerSha256":"a","inputSha256":"b"}),
        );
        index(&mut c, 3, 2, &[]);
        index(
            &mut c,
            5,
            4,
            &[
                part("developer", "a", 1, 1),
                part("user", "b", 2, 1),
                part("user", "b", 2, 3),
            ],
        );
        c.push(6, "core.gap", &json!({}));
        index(&mut c, 8, 7, &[]);
        let mut r = BTreeMap::from([
            (2, json!({"seq":2,"previous":null})),
            (4, json!({"seq":4,"previous":null,"needsReview":true})),
            (7, json!({"seq":7,"previous":"h","previousRequest":4})),
        ]);
        let inputs = c.join(&mut r);
        assert_eq!(inputs[1]["matches"], json!([4]));
        assert_eq!(r[&2]["context"]["items"][1]["state"], "unknown");
        assert_eq!(
            r[&4]["context"]["items"][1]["positions"],
            json!([[2, 1], [2, 3]])
        );
        assert_eq!(r[&4]["needsReview"], true);
        assert_eq!(r[&7]["context"]["items"][1]["state"], "unknown");
    }

    #[test]
    fn delayed_compaction_breaks_old_proof_but_allows_new_direct_evidence() {
        let mut c = prepared();
        index(&mut c, 3, 2, &[part("user", "b", 1, 1)]);
        index(&mut c, 5, 4, &[]);
        c.push(
            6,
            "item/completed",
            &json!({"captured":30,"payload":{"type":"contextCompaction"}}),
        );
        index(&mut c, 8, 7, &[]);
        index(&mut c, 10, 9, &[part("user", "b", 1, 1)]);
        index(&mut c, 12, 11, &[]);
        let mut r = BTreeMap::from([
            (2, json!({"seq":2,"sourceTime":20})),
            (
                4,
                json!({"seq":4,"sourceTime":40,"previous":"h","previousRequest":2}),
            ),
            (7, json!({"seq":7,"sourceTime":50,"previous":null})),
            (9, json!({"seq":9,"sourceTime":60,"previous":null})),
            (
                11,
                json!({"seq":11,"sourceTime":70,"previous":"new","previousRequest":9}),
            ),
        ]);
        let inputs = c.join(&mut r);
        assert_eq!(inputs[1]["matches"], json!([2, 9]));
        for n in [4, 7] {
            assert_eq!(r[&n]["context"]["items"][1]["state"], "unknown");
        }
        assert_eq!(r[&11]["context"]["items"][1]["state"], "referenced");
        assert_eq!(r[&11]["context"]["items"][1]["prior"], 9);
    }
}
