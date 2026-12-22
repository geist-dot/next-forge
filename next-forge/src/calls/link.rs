//! Explicit edges only. A Code Mode wrapper may transform or discard the child result.
use super::*;
use std::collections::HashSet;
#[derive(Default, Clone)]
pub(super) struct Output {
    hash: Sha256,
    bytes: usize,
    count: u64,
    first: i64,
    last: i64,
    aggregate: Option<(usize, String)>,
    prefix: Option<(usize, bool)>,
    completions: u64,
    late: bool,
    receipt: Value,
}
impl Output {
    pub(super) fn add(&mut self, seq: i64, s: &str) {
        if self.count == 0 {
            self.first = seq;
        }
        self.late |= self.completions > 0;
        self.prefix = None;
        self.last = seq;
        self.count += 1;
        self.bytes += s.len();
        self.hash.update(s.as_bytes());
    }
    pub(super) fn finish(&mut self, p: &Value, receipt: &Value) {
        self.receipt = receipt.clone();
        self.completions += 1;
        self.prefix = None;
        self.aggregate = p["aggregatedOutput"].as_str().map(|s| (s.len(), hash(s)));
        // Only a byte-exact suffix match can explain the difference as a missing prefix.
        if let Some(s) = p["aggregatedOutput"].as_str()
            && self.bytes > 0
            && s.len() > self.bytes
        {
            let n = s.len() - self.bytes;
            if let Some(tail) = s.get(n..)
                && hash(tail) == hex(self.hash.clone().finalize())
            {
                static CSI: LazyLock<Regex> =
                    LazyLock::new(|| Regex::new(r"^(?:\x1b\[[0-?]*[ -/]*[@-~])+$").unwrap());
                self.prefix = Some((n, CSI.is_match(&s[..n])));
            }
        }
    }
    pub(super) fn summary(self) -> Value {
        let recorded = hex(self.hash.finalize());
        let same = self
            .aggregate
            .as_ref()
            .filter(|_| self.count > 0)
            .map(|(_, h)| *h == recorded);
        json!({"storedSha256":recorded,"receipt":self.receipt,"afterCompletion":self.late,"completions":self.completions,"chunks":self.count,"bytes":self.bytes,"first":self.first,"last":self.last,
            "aggregateBytes":self.aggregate.map(|a|a.0),"samePublicText":same,
            "receiptPrefixBytes":self.prefix.map(|p|p.0),"terminalControlsOnly":self.prefix.map(|p|p.1)})
    }
}
impl Call {
    pub(super) fn check_streams(&mut self, active: bool) {
        if self.streams.is_empty() {
            return;
        }
        let o = self.output.as_ref().unwrap_or(&Value::Null);
        let rx = &o["receipt"]["captured"];
        let mut bytes = 0u64;
        let mut chunks = 0u64;
        let mut nonempty = 0;
        let mut last = &Value::Null;
        let mut gap = None;
        for m in &self.streams {
            self.needs_review |= m["archive"].is_object() && m["archive"]["state"] != "sealed";
            if m["measured"].is_null() || m["closed"] != true {
                gap = Some(if active && m["measured"].is_null() {
                    "pending"
                } else {
                    "unconfirmed"
                });
                continue;
            }
            let raw = &m["collected"];
            let received = &m["received"];
            let sent = &m["emitted"];
            let public = &m["public_text"];
            if m["lagged"] != 0 || raw != received {
                gap = Some("subscriber_gap");
            } else if m["limited"] == true {
                gap = Some("delta_limit");
            } else if received["sha256"] != sent["sha256"] || received["bytes"] != sent["bytes"] {
                gap = Some("emit_gap");
            } else if m["lossy"] == true {
                gap = Some("utf8_loss");
            }
            let size = public["bytes"].as_u64().unwrap_or_default();
            bytes += size;
            chunks += public["chunks"].as_u64().unwrap_or_default();
            if size > 0 {
                nonempty += 1;
                last = public;
            }
        }
        let status = if self.ambiguous {
            "ambiguous"
        } else if let Some(why) = gap {
            why
        } else if rx.is_null() {
            if active { "pending" } else { "no_receipt" }
        } else if rx["bytes"] != bytes
            || rx["chunks"] != chunks
            || (nonempty == 1 && last["sha256"] != rx["sha256"])
        {
            "public_gap"
        } else if o["chunks"] != chunks || o["afterCompletion"] == true || o["completions"] != 1 {
            "record_gap"
        } else if o["receipt"]["redacted"] != 0 {
            "redacted"
        } else if o["storedSha256"] != rx["sha256"] || o["bytes"] != bytes {
            "record_gap"
        } else if nonempty > 1 {
            "counts_only"
        } else {
            "matched"
        };
        self.stream_status = Some(status.to_string());
        self.needs_review |= !matches!(status, "pending" | "matched" | "redacted");
    }
}
impl Projection {
    pub(super) fn transport(&mut self, seq: i64, k: &str, v: &Value) {
        let n = v["request"].as_u64().unwrap_or(0);
        let Some(req) = self.requests.get_mut(&n) else {
            self.issues += 1;
            return;
        };
        match k {
            "core.request_shape"=>{
                req["previous"]=v["previous"].clone();req["items"]=v["items"].clone();
                req["outputs"]=v["outputs"].clone();
            }
            "core.proposal"=>self.proposals.push(json!({"seq":seq,"source":v["source"],"request":n,"call":v["proposed"],"tool":v["tool"]})),
            "core.response"=>{
                req["response"]=v["state"].clone();req["responseEvent"]=json!(seq);
                if v["state"]=="created" {req["createdEvent"]=json!(seq);}
                if !v["fingerprint"].is_null(){
                    if req["responseHash"].is_string() && req["responseHash"]!=v["fingerprint"] {
                        self.issues+=1;req["idConflict"]=json!(true);
                    }
                    req["responseHash"]=v["fingerprint"].clone();
                }
            }
            _=>{}
        }
    }
    pub(super) fn link(&mut self, active: bool) {
        let mut responses: HashMap<String, Option<u64>> = HashMap::new();
        for (&n, r) in &mut self.requests {
            if let Some(key) = r["previous"].as_str()
                && let Some(Some(id)) = responses.get(key)
            {
                r["previousRequest"] = json!(id);
            }
            if let Some(key) = r["responseHash"].as_str()
                && r["response"] == "completed"
                && r["idConflict"] != true
            {
                responses
                    .entry(key.to_owned())
                    .and_modify(|x| *x = None)
                    .or_insert(Some(n));
            }
            let incomplete = r["streamOpened"] == false
                || matches!(text(r, "response"), "failed" | "dropped")
                || (!active && r["items"].is_number() && r["response"] != "completed");
            r["needsReview"] = json!(incomplete || r["idConflict"] == true || r["parsed"] == false);
        }
        let mut owners: HashMap<String, Option<u64>> = HashMap::new();
        let mut observations: HashMap<String, Vec<Value>> = HashMap::new();
        let mut calls = HashMap::new();
        let mut latest = HashMap::new();
        let mut commands = HashMap::new();
        for (&span, c) in &self.calls {
            if !c.ambiguous {
                calls.insert(c.call.clone(), span);
                for session in &c.sessions {
                    commands.insert((c.call.clone(), *session), span);
                }
            }
            if let Some(cell) = &c.cell {
                if c.cell_opened {
                    owners
                        .entry(cell.clone())
                        .and_modify(|v| *v = None)
                        .or_insert(Some(span));
                }
                for o in &c.observations {
                    observations.entry(cell.clone()).or_default().push(json!({
                        "span":span,"source":o["source"],"state":o["state"],"items":o["items"],
                        "observationEvent":o["seq"],"requests":c.requests,"history":c.history
                    }));
                }
            }
            for e in &c.effects {
                let n = e["source"].as_u64().unwrap_or(0);
                let last = latest.entry(text(e, "target").to_string()).or_insert(0);
                *last = (*last).max(n);
            }
        }
        // Matched id is required in both directions, even when proposals are retried.
        let mut seen = HashSet::new();
        for p in &self.proposals {
            if !seen.insert(text(p, "call")) {
                calls.remove(text(p, "call"));
            }
        }
        for p in &mut self.proposals {
            if let Some(span) = calls.get(text(p, "call"))
                && *span > p["source"].as_u64().unwrap_or(u64::MAX)
                && let Some(call) = self.calls.get_mut(span)
                && call.origin != "code_mode"
            {
                p["span"] = json!(span);
                call.proposal = Some(p.clone());
            }
        }
        let mut members = vec![];
        let mut polls = vec![];
        for (&span, c) in &mut self.calls {
            if let Some(cell) = &c.cell
                && !c.cell_opened
            {
                if let Some(Some(owner)) = owners.get(cell)
                    && *owner < span
                {
                    c.cell_owner = Some(*owner);
                    if c.origin == "code_mode" {
                        members.push((*owner, span));
                        let ended = c
                            .stages
                            .iter()
                            .find(|s| s["phase"] == "result")
                            .and_then(|s| s["source"].as_u64());
                        if let Some(ended) = ended
                            && let Some(list) = observations.get(cell)
                        {
                            c.parent_outputs = list
                                .iter()
                                .filter(|o| o["source"].as_u64().is_some_and(|s| s > ended))
                                .cloned()
                                .collect();
                        }
                    }
                } else if !active {
                    c.needs_review = true;
                    self.issues += 1;
                }
            }
            if let Some(p) = &mut c.poll {
                let key = (
                    text(p, "original").to_owned(),
                    p["session"].as_i64().unwrap_or(-1),
                );
                if let Some(&original) = commands.get(&key)
                    && original < span
                {
                    p["owner"] = json!(original);
                    polls.push((original, span));
                } else if !active {
                    c.needs_review = true;
                    self.issues += 1;
                }
            }
            for e in &mut c.effects {
                let target = text(e, "target");
                let disk = &self.snapshot[target];
                let later =
                    latest.get(target).copied().unwrap_or(0) > e["source"].as_u64().unwrap_or(0);
                let state = if later {
                    "superseded"
                } else if self.measurements.is_none() || !disk.is_object() {
                    "unverified"
                } else if disk["digest"] == e["after"] {
                    "matched"
                } else {
                    "different"
                };
                if state == "different" || (!active && state == "unverified") {
                    c.needs_review = true;
                }
                e["verification"] = json!(state);
                if disk.is_object() {
                    e["file"] = disk["path"].clone();
                    e["measured"] = disk["digest"].clone();
                }
            }
        }
        for (owner, child) in members {
            if let Some(c) = self.calls.get_mut(&owner) {
                c.members.push(child);
            }
        }
        for (owner, child) in polls {
            if let Some(c) = self.calls.get_mut(&owner) {
                c.polls.push(child);
            }
        }
        self.sessions(active);
    }
    fn sessions(&mut self, active: bool) {
        let roots: Vec<_> = self
            .calls
            .values()
            .filter(|c| !c.sessions.is_empty())
            .map(|c| c.span)
            .collect();
        for span in roots {
            let owner = &self.calls[&span];
            let mut codes = std::collections::BTreeSet::new();
            let mut bytes = 0u64;
            let mut omitted = 0u64;
            let mut reads = 0;
            let mut returned = false;
            for id in std::iter::once(&span).chain(owner.polls.iter()) {
                for chunk in &self.calls[id].command {
                    if let Some(n) = chunk["exitCode"].as_i64() {
                        codes.insert(n);
                    }
                    bytes += chunk["bytes"].as_u64().unwrap_or(0);
                    omitted += chunk["omitted"].as_u64().unwrap_or(0);
                    reads += 1;
                    returned |= chunk["pending"] == false;
                }
            }
            let receipt = owner
                .public
                .iter()
                .find(|e| e["kind"] == "item/completed" && e["type"] == "commandExecution");
            let receipt_code = receipt.and_then(|e| e["exitCode"].as_i64());
            let core_code = codes.first().copied();
            if let Some(n) = receipt_code {
                codes.insert(n);
            }
            let exit = codes.first().copied().filter(|_| codes.len() == 1);
            let unresolved = active && !returned && receipt.is_none();
            let missing = !active && (!returned || receipt_code.is_none() || core_code.is_none());
            let missing_deltas = !active
                && owner.output.as_ref().is_some_and(|o| {
                    o["chunks"] == 0 && o["aggregateBytes"].as_u64().is_some_and(|n| n > 0)
                });
            let out_of_order = owner.output.as_ref().is_some_and(|o| {
                o["afterCompletion"] == true || o["completions"].as_u64().is_some_and(|n| n > 1)
            });
            let aggregate = owner
                .output
                .as_ref()
                .and_then(|o| o["aggregateBytes"].as_u64());
            let diff = owner
                .output
                .as_ref()
                .is_some_and(|o| o["samePublicText"] == false && o["terminalControlsOnly"] != true);
            let missing_text = !active && aggregate.is_none() && bytes > 0;
            let unequal_size = aggregate.is_some_and(|n| n != bytes) && (!active || returned);
            let summary = json!({"missingDeltas":missing_deltas,"missingText":missing_text,"irregularOrder":out_of_order,"reads":reads,"bytes":bytes,"omitted":omitted,"coreExit":core_code,"publicExit":receipt_code,"exitCode":exit,
                 "pending":unresolved,"incomplete":missing,"receiptBytesMatch":aggregate.map(|n|n==bytes),
                 "receiptEvent":receipt.map(|e|e["seq"].clone())});
            let call = self.calls.get_mut(&span).unwrap();
            if codes.len() > 1 && !call.exit_conflict {
                self.issues += 1;
                call.exit_conflict = true;
            }
            call.nonzero_exit |= codes.iter().any(|n| *n != 0);
            call.needs_review |= call.nonzero_exit
                || call.exit_conflict
                || missing
                || diff
                || omitted > 0
                || unequal_size
                || missing_deltas
                || missing_text
                || out_of_order;
            call.session_summary = Some(summary);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn call(n: u64) -> Call {
        Call {
            span: n,
            call: format!("c{n}"),
            outcome: Some("success".into()),
            ..Call::default()
        }
    }
    #[test]
    fn interleaved_cells_require_the_right_observation_after_return() {
        let mut p = Projection::default();
        for (id, key) in [(1, "a"), (2, "b")] {
            let mut owner = call(id);
            owner.cell = Some(key.into());
            owner.cell_opened = true;
            owner.observations = vec![json!({"source":5}), json!({"source":id+10})];
            owner.requests = vec![id + 20];
            p.calls.insert(id, owner);
            let child = id + 2;
            p.calls.insert(
                child,
                Call {
                    cell: Some(key.into()),
                    origin: "code_mode".into(),
                    stages: vec![json!({"source":9,"phase":"result"})],
                    ..call(child)
                },
            );
        }
        p.link(false);
        for id in 1..=2 {
            let c = &p.calls[&(id + 2)];
            assert_eq!(c.cell_owner, Some(id));
            assert!(c.requests.is_empty());
            assert_eq!(c.parent_outputs.len(), 1);
            assert_eq!(c.parent_outputs[0]["requests"], json!([id + 20]));
        }
    }
    #[test]
    fn polling_requires_both_ids_and_disagreeing_exits_are_not_resolved() {
        let mut p = Projection::default();
        p.calls.insert(
            1,
            Call {
                sessions: vec![17],
                public: vec![
                    json!({"kind":"item/completed","type":"commandExecution","exitCode":0}),
                ],
                ..call(1)
            },
        );
        for (id, original, session) in [(2, "c2", 17), (3, "c1", 18), (4, "c1", 17)] {
            p.calls.insert(
                id,
                Call {
                    poll: Some(json!({"original":original,"session":session})),
                    command: vec![json!({"exitCode":7,"pending":false})],
                    ..call(id)
                },
            );
        }
        p.link(false);
        let c = &p.calls[&1];
        assert_eq!(c.polls, vec![4]);
        assert!(c.exit_conflict && c.needs_review && c.nonzero_exit);
        assert!(c.session_summary.as_ref().unwrap()["exitCode"].is_null());
        assert!(p.calls[&2].needs_review && p.calls[&3].needs_review);
    }
    #[test]
    fn zero_exit_does_not_certify_missing_output_or_missing_receipt() {
        for (public, out, field) in [
            (vec![], json!({}), "incomplete"),
            (
                vec![json!({"kind":"item/completed","type":"commandExecution","exitCode":0})],
                json!({"chunks":0,"aggregateBytes":10}),
                "missingDeltas",
            ),
            (
                vec![json!({"kind":"item/completed","type":"commandExecution","exitCode":0})],
                json!({"chunks":1}),
                "missingText",
            ),
            (
                vec![json!({"kind":"item/completed","type":"commandExecution","exitCode":0})],
                json!({"chunks":1,"aggregateBytes":10,"afterCompletion":true}),
                "irregularOrder",
            ),
        ] {
            let mut p = Projection::default();
            p.calls.insert(
                1,
                Call {
                    sessions: vec![1],
                    command: vec![json!({"exitCode":0,"pending":false,"bytes":10})],
                    output: Some(out),
                    public,
                    ..call(1)
                },
            );
            p.link(false);
            assert!(p.calls[&1].needs_review);
            assert_eq!(p.calls[&1].session_summary.as_ref().unwrap()[field], true);
        }
    }
    #[test]
    fn only_an_exact_csi_prefix_accounts_for_terminal_bytes() {
        for (prefix, ok) in [
            ("\x1b[?25h\x1b[0m", true),
            ("lost ", false),
            ("\x1b[31m日", false),
        ] {
            let mut o = Output::default();
            o.add(1, "甲");
            o.add(2, "乙");
            o.finish(
                &json!({"aggregatedOutput":format!("{prefix}甲乙")}),
                &Value::Null,
            );
            assert_eq!(o.summary()["terminalControlsOnly"], ok);
        }
        let mut o = Output::default();
        o.add(1, "甲");
        o.finish(&json!({"aggregatedOutput":"\x1b[31m乙"}), &Value::Null);
        assert!(o.summary()["terminalControlsOnly"].is_null());
    }
    #[test]
    fn a_missing_directory_end_does_not_leave_a_completed_round_live() {
        let mut p = Projection::default();
        p.push(1, "files.watch_start", &json!({}));
        assert_eq!(
            p.finish("test", 1, 1, false)["directory"]["status"],
            "interrupted"
        );
    }
}
