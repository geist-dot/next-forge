//! Read model. This joins exact identifiers in a single SQLite snapshot. Receiving an
//! output again on a later request never creates a second tool invocation.
use crate::{store, *};
use rusqlite::params;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
mod link;
mod usage;
#[derive(Serialize, Default, Clone)]
#[serde(rename_all = "camelCase")]
struct Call {
    span: u64,
    call: String,
    tool: String,
    origin: String,
    stages: Vec<Value>,
    policies: Vec<String>,
    gate: Option<Value>,
    attempts: u64,
    patch: Vec<Value>,
    handler: Option<String>,
    outcome: Option<String>,
    history: Option<u64>,
    requests: Vec<u64>,
    public: Vec<Value>,
    sessions: Vec<i64>,
    command: Vec<Value>,
    elapsed_us: Option<u64>,
    ambiguous: bool,
    proposal: Option<Value>,
    cell: Option<String>,
    cell_owner: Option<u64>,
    members: Vec<u64>,
    observations: Vec<Value>,
    parent_outputs: Vec<Value>,
    poll: Option<Value>,
    polls: Vec<u64>,
    effects: Vec<Value>,
    output: Option<Value>,
    streams: Vec<Value>,
    stream_status: Option<String>,
    session_summary: Option<Value>,
    #[serde(skip)]
    cell_opened: bool,
    nonzero_exit: bool,
    exit_conflict: bool,
    needs_review: bool,
    #[serde(skip)]
    start: u64,
}
#[derive(Default, Clone)]
struct Projection {
    calls: BTreeMap<u64, Call>,
    requests: BTreeMap<u64, Value>,
    receipts: HashMap<String, Vec<i64>>,
    public: HashMap<String, Vec<Value>>,
    report: Value,
    snapshot: Value,
    round: Value,
    watch: Value,
    recent: std::collections::VecDeque<Value>,
    proposals: Vec<Value>,
    outputs: HashMap<String, link::Output>,
    last: u64,
    issues: usize,
    measurements: Option<i64>,
    unavailable: Vec<i64>,
    context: report::Context,
    usage: usage::Usage,
}
impl Projection {
    fn push(&mut self, seq: i64, k: &str, v: &Value) {
        self.context.push(seq, k, v);
        match k {
            "thread/tokenUsage/updated" | "core.generation_slot" => self.usage.push(seq, k, v),
            "files.watch_start" => self.watch = json!({"status":"active","observations":0}),
            "files.watch_gap" => self.watch["status"] = json!("gap"),
            "files.watch_end" => self.watch = v.clone(),
            "files.activity" => {
                for change in v["changes"].as_array().into_iter().flatten() {
                    if self.recent.len() == 32 {
                        self.recent.pop_front();
                    }
                    let mut event = change.clone();
                    event["seq"] = json!(seq);
                    self.watch["observations"] = change["n"].clone();
                    self.recent.push_back(event);
                }
            }
            "files.measured" => {
                self.measurements = Some(seq);
                self.snapshot = v["observed"].clone();
                self.round = v["round"].clone();
            }
            "item/commandExecution/outputDelta" => {
                let p = &v["payload"];
                let key = forge_observer::ident(text(p, "itemId"));
                if !key.is_empty() {
                    self.outputs
                        .entry(key)
                        .or_default()
                        .add(seq, text(p, "delta"));
                }
            }
            "core.request_shape" | "core.response" | "core.proposal" => self.transport(seq, k, v),
            "request.observed" => self
                .receipts
                .entry(text(v, "bodySha256").into())
                .or_default()
                .push(seq),
            "item/started" | "item/completed" => {
                let p = &v["payload"];
                let id = text(p, "id");
                if !id.is_empty()
                    && matches!(
                        text(p, "type"),
                        "fileChange" | "commandExecution" | "mcpToolCall" | "dynamicToolCall"
                    )
                {
                    if k == "item/completed" && p["type"] == "commandExecution" {
                        self.outputs
                            .entry(forge_observer::ident(id))
                            .or_default()
                            .finish(p, &v["outputReceipt"]);
                    }
                    self.public.entry(forge_observer::ident(id)).or_default()
                        .push(json!({"seq":seq,"kind":k,"type":p["type"],"status":p["status"],"exitCode":p["exitCode"]}));
                }
            }
            "core.report" => self.report = v.clone(),
            "core.gap" => self.report = json!({"state":"gap","issue":v["reason"]}),
            "core.request_encoded" => {
                let n = v["source"].as_u64().unwrap_or(0);
                if v["parsed"] != true {
                    self.issues += 1;
                }
                self.requests.insert(n,json!({"source":n,"seq":seq,"sourceTime":v["sourceTime"],"transport":v["transport"],"bytes":v["bytes"],"sha256":v["sha256"],"parsed":v["parsed"]}));
            }
            "core.stream_returned" => {
                if let Some(req) = self.requests.get_mut(&v["request"].as_u64().unwrap_or(0)) {
                    req["streamOpened"] = v["ok"].clone();
                    req["streamEvent"] = json!(seq);
                } else {
                    self.issues += 1;
                }
            }
            _ => {}
        }
        if !k.starts_with("core.") {
            return;
        }
        self.last = self.last.max(v["source"].as_u64().unwrap_or(0));
        let Some(span) = v["span"].as_u64() else {
            return;
        };
        let us = v["elapsedUs"].as_u64().unwrap_or(0);
        if k == "core.dispatched" {
            self.calls.insert(
                span,
                Call {
                    span,
                    start: us,
                    call: text(v, "call").to_owned(),
                    tool: text(v, "tool").to_owned(),
                    origin: text(v, "origin").to_owned(),
                    ..Call::default()
                },
            );
        }
        let Some(call) = self.calls.get_mut(&span) else {
            self.issues += 1;
            return;
        };
        if call.call != text(v, "call") {
            self.issues += 1;
            return;
        }
        call.stages.push(json!({"phase":v["phase"],"source":v["source"],"seq":seq,"offsetUs":us.saturating_sub(call.start)}));
        match k {
            "core.stream_opened"=>call.streams.push(json!({"channel":v["channel"],"opened":seq})),
            "core.stream_measured"=>{
                if let Some(m)=call.streams.iter_mut().find(|s|s["channel"]==v["channel"] && s["measured"].is_null()){
                    m["measured"]=json!(seq);
                    for field in ["collected","received","emitted","public_text","lagged","closed","lossy","limited","archive"]{m[field]=v[field].clone();}
                }else{self.issues+=1;}
            },
            "core.tool_decision"=>call.gate=Some(json!({"seq":seq,"allowed":v["allowed"],"sha256":v["sha256"]})),
            "core.cell_opened"=>{call.cell=Some(text(v,"cell").into());call.cell_opened=true;}
            "core.cell_member"=>call.cell=Some(text(v,"cell").into()),
            "core.cell_observed"=>{
                call.cell=Some(text(v,"cell").into());
                call.observations.push(json!({"seq":seq,"source":v["source"],"state":v["state"],"items":v["items"]}));
            }
            "core.poll_session"=>call.poll=Some(json!({"seq":seq,"session":v["session"],"original":v["original"]})),
            "core.patch_effect"=>call.effects.push(json!({"seq":seq,"source":v["source"],"target":v["target"],"before":v["before"],"after":v["after"]})),
            "core.policy"=>call.policies.push(text(v,"decision").into()),
            "core.attempt_started"=>call.attempts+=1,
            "core.process_opened"=>call.sessions.push(v["session"].as_i64().unwrap_or_default()),
            "core.command_output"=>call.command.push(json!({"seq":seq,"exitCode":v["exit_code"],"bytes":v["bytes"],"omitted":v["omitted"],"pending":v["pending"]})),
            "core.patch_returned"=>call.patch.push(json!({"ok":v["ok"],"changes":v["changes"],"exact":v["exact"],"seq":seq})),
            "core.handler_exited"=>call.handler=Some(text(v,"outcome").into()),
            "core.result"=>{
                call.outcome=Some(text(v,"outcome").into());
                call.elapsed_us=Some(us.saturating_sub(call.start));
            }
            "core.history_returned"=>call.history=Some(v["source"].as_u64().unwrap_or(0)),
            "core.included"=>{
                let req=v["request"].as_u64().unwrap_or(0);
                if self.requests.contains_key(&req) && !call.requests.contains(&req){call.requests.push(req);}
                else {self.issues+=1;}
            }
            _=>{}
        }
    }
    fn finish(mut self, id: &str, rev: u64, cursor: i64, active: bool) -> Value {
        let mut ids = HashMap::<String, usize>::new();
        for call in self.calls.values() {
            *ids.entry(call.call.clone()).or_default() += 1;
        }
        for call in self.calls.values_mut() {
            call.ambiguous = ids[&call.call] != 1;
            if call.ambiguous {
                self.issues += 1;
                call.requests.clear();
                call.history = None;
            } else {
                call.public = self.public.remove(&call.call).unwrap_or_default();
                call.output = self.outputs.remove(&call.call).map(link::Output::summary);
            }
            let mut codes = call
                .public
                .iter()
                .chain(&call.command)
                .filter_map(|v| v["exitCode"].as_i64());
            if let Some(first) = codes.next() {
                call.nonzero_exit = first != 0;
                for code in codes {
                    call.nonzero_exit |= code != 0;
                    call.exit_conflict |= first != code;
                }
            }
            if call.exit_conflict {
                self.issues += 1;
            }
            call.needs_review = call.ambiguous
                || call.nonzero_exit
                || call
                    .patch
                    .iter()
                    .any(|p| p["ok"] == false || p["exact"] == false)
                || call
                    .public
                    .iter()
                    .any(|e| e["status"] == "failed" || e["status"] == "declined")
                || call.outcome.as_deref().is_some_and(|s| s != "success")
                || (!active && call.outcome.is_none());
            call.check_streams(active);
        }
        if !active && self.watch["status"] == "active" {
            self.watch["status"] = json!("interrupted");
        }
        self.link(active);
        let inputs = self.context.join(&mut self.requests);
        for req in self.requests.values_mut() {
            req["matchingReceipts"] = json!(
                self.receipts
                    .get(text(req, "sha256"))
                    .cloned()
                    .unwrap_or_default()
            );
        }
        if self.report.is_null() {
            let state = if active {
                if self.last > 0 { "live" } else { "waiting" }
            } else {
                "unavailable"
            };
            self.report = json!({"state":state,"confirmed":self.last});
        }
        let usage = self.usage.summary(
            self.requests
                .values()
                .filter(|r| r["response"] == "completed")
                .count(),
        );
        json!({"id":id,"rev":rev,"cursor":cursor,"unavailableBlocks":self.unavailable,"usage":usage,"source":self.report,"issues":self.issues,
            "inputs":inputs,"unlinkedPublic":self.public.into_iter().collect::<BTreeMap<_,_>>(),"proposals":self.proposals,
            "directory":self.watch,"recentFiles":self.recent,
            "round":self.round,"measurementEvent":self.measurements,"calls":self.calls.into_values().collect::<Vec<_>>(),
            "requests":self.requests.into_values().collect::<Vec<_>>()})
    }
}
pub fn query(q: &Value) -> Result<Value> {
    let mut conn = store::db()?;
    let c = conn.transaction()?;
    snapshot(&c, q)
}
// One incremental read model per caller, no raw stdout buffers. Consult the
// current database snapshot for work state even when no new events arrived.
struct Tail {
    key: (PathBuf, String, u64, i64),
    cursor: i64,
    model: Projection,
}
thread_local! {static TAIL:std::cell::RefCell<Option<Tail>>=const{std::cell::RefCell::new(None)};}
pub(crate) fn snapshot(c: &rusqlite::Connection, q: &Value) -> Result<Value> {
    let id = text(q, "id");
    let w = store::load(c, id)?;
    let rev = q["rev"].as_u64().unwrap_or(w.rev);
    ensure!(rev > 0 && rev <= w.rev, "轮次不存在");
    let active = rev == w.rev
        && matches!(
            w.status.as_str(),
            "queued" | "starting" | "running" | "stopping"
        );
    let cursor = c.query_row(
        "SELECT coalesce(max(seq),0) FROM events WHERE work=?",
        [id],
        |r| r.get(0),
    )?;
    let key = (root(), id.to_owned(), rev, w.created);
    let prior = TAIL
        .with_borrow_mut(Option::take)
        .filter(|t| q["fresh"] != true && t.key == key && t.cursor <= cursor);
    let (after, mut p) = prior.map(|t| (t.cursor, t.model)).unwrap_or_default();
    let mut stmt=c.prepare("SELECT seq,kind,body FROM events INDEXED BY feed WHERE work=? AND rev=? AND seq>? AND (kind GLOB 'core.*' OR kind IN ('thread/tokenUsage/updated','thread/compacted','context.prepared','control.sending','request.observed','files.measured','files.watch_start','files.watch_end','files.watch_gap','files.activity','item/started','item/completed','item/commandExecution/outputDelta')) ORDER BY seq")?;
    let mut rows = stmt.query(params![id, rev, after])?;
    while let Some(row) = rows.next()? {
        let seq = row.get(0)?;
        let mut data = serde_json::from_str(&row.get::<_, String>(2)?)?;
        if !delivery_stream::expand_or_flag(c, seq, &mut data) {
            p.issues += 1;
            if p.unavailable.len() < 100 {
                p.unavailable.push(seq);
            }
            continue;
        }
        p.push(seq, &row.get::<_, String>(1)?, &data);
    }
    if p.unavailable.is_empty()
        && p.calls.len() <= 1000
        && p.requests.len() <= 512
        && p.outputs.len() <= 2000
        && p.snapshot.as_object().is_none_or(|v| v.len() <= 2048)
    {
        TAIL.with_borrow_mut(|cache| {
            *cache = Some(Tail {
                key,
                cursor,
                model: p.clone(),
            })
        });
    }
    Ok(p.finish(id, rev, cursor, active))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_failure_survives_successful_dispatch() {
        let mut p = Projection::default();
        p.push(
            1,
            "item/completed",
            &json!({"payload":{"type":"commandExecution","id":"X","status":"failed","exitCode":7}}),
        );
        p.push(
            2,
            "core.dispatched",
            &json!({"span":1,"call":"X","source":1}),
        );
        p.push(
            3,
            "core.dispatched",
            &json!({"span":2,"call":"Y","source":2}),
        );
        p.push(
            4,
            "core.result",
            &json!({"span":2,"call":"Y","outcome":"success"}),
        );
        p.push(
            5,
            "core.result",
            &json!({"span":1,"call":"X","outcome":"success"}),
        );
        p.push(
            6,
            "core.command_output",
            &json!({"span":1,"call":"X","exit_code":0}),
        );
        let v = p.finish("test", 1, 6, false);
        let x = &v["calls"][0];
        assert!(x["nonzeroExit"] == true && x["exitConflict"] == true && x["needsReview"] == true);
        assert_eq!(v["calls"][1]["needsReview"], false);
        assert_eq!(v["issues"], 1);
    }
    #[test]
    fn duplicate_identity_never_joins_to_a_single_call() {
        let mut p = Projection::default();
        for span in [2, 4] {
            p.push(
                span,
                "core.dispatched",
                &json!({"span":span,"call":"dup","source":span}),
            );
        }
        p.push(
            5,
            "item/completed",
            &json!({"payload":{"type":"fileChange","id":"dup"}}),
        );
        p.push(
            6,
            "core.history_returned",
            &json!({"span":2,"call":"dup","source":6}),
        );
        let v = p.finish("test", 1, 6, false);
        for item in v["calls"].as_array().unwrap() {
            assert!(
                item["ambiguous"] == true
                    && item["public"] == json!([])
                    && item["history"].is_null()
            );
        }
    }
}
