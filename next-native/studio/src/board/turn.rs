use super::*;
/// Compile a fresh packet every round. Only this adapter can attach a local execution ticket.
impl Board {
    #[cfg(test)]
    pub fn packet(
        &self,
        home: &Path,
        who: &str,
        scope: &str,
        bytes: usize,
        pull: &[String],
    ) -> Result<V> {
        let m = self.assemble(home, who, scope, bytes, pull)?;
        self.enrich(m, who, scope)
    }
    #[cfg(any(feature = "online", test))]
    fn enrich(&self, mut m: V, who: &str, scope: &str) -> Result<V> {
        let a = self.area(scope)?;
        let mut files = vec![];
        if self.allowed(who, scope, "inspect") && a.gate == "open" {
            for path in &a.files {
                let row = if let Some(chosen) = self.chosen.get(path) {
                    if self.visible(who, scope, &chosen.item).is_none() {
                        continue;
                    }
                    let item = self.items.get(&chosen.item).context("unknown proposal")?;
                    ensure!(self.valid_item(&chosen.item), "source expired");
                    Some(&item.data)
                } else {
                    self.base.get(path)
                };
                files.push(json!({"path":path,"base":row.map_or("new",|b|&b.sha)}));
            }
        }
        let hidden = m["omitted"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["why"] == "older_version_in_catalog")
            .count();
        if hidden > 0 {
            m["olderVersions"] = json!({"count":hidden,"tool":"catalog","filter":"path"});
        }
        m["fileCatalog"] = json!(files);
        m["tests"] = json!(a.must);
        let known = ["included", "references"]
            .into_iter()
            .flat_map(|kind| m[kind].as_array().unwrap())
            .filter_map(|v| v["id"].as_str())
            .collect::<Set<_>>();
        m["priorProposals"]=V::Array(self.items.iter().filter(|(k,i)|i.scope==scope&&i.kind=="artifact"&&known.contains(k.as_str()))
            .map(|(k,i)|json!({"id":k,"path":i.path,"sha256":i.data.sha,"selected":i.path.as_ref().is_some_and(|p|self.chosen.get(p).is_some_and(|x|x.item==*k))})).collect());
        Ok(m)
    }
    #[cfg(any(feature = "online", test))]
    pub fn reserve(&mut self, home: &Path, request: Request<'_>) -> Result<V> {
        let Request {
            ticket: k,
            who,
            scope,
            budget,
            pull,
            prompt,
            trigger,
        } = request;
        if let Some(mid) = trigger {
            ensure!(
                self.due().iter().any(|j| j["trigger"] == mid
                    && j["session"] == who
                    && j["scope"] == scope
                    && j["prompt"] == prompt),
                "stale trigger"
            );
            self.mail
                .get_mut(mid)
                .unwrap()
                .states
                .insert("activated".into(), self.seq + 1);
        }
        let text = bounded(prompt)?;
        let user = put(home, text.as_bytes())?;
        let request = json!({"op":"start","id":k,"session":who,"scope":scope,"bytes":budget,"pull":pull,"currentPrompt":user.sha});
        self.execute(home, USER, &request)?;
        let mut packet = self.enrich(self.flights[k].manifest.clone(), who, scope)?;
        for row in packet["included"].as_array_mut().unwrap() {
            let data = &self.items[field(row, "id")?].data;
            row["text"] = json!(String::from_utf8(get(home, data)?)?);
        }
        let routes = packet["priorProposals"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| self.visible(who, scope, v["id"].as_str()?))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        let f = self.flights.get_mut(k).unwrap();
        f.via.extend(routes);
        f.via.sort();
        f.via.dedup();
        packet["user"] = json!(text);
        let digest = hash(serde_json::to_vec(&packet)?);
        f.manifest["packetSHA256"] = json!(digest);
        f.manifest["user"] = json!(user);
        f.manifest["trigger"] = json!(trigger);
        f.manifest["fileCatalog"] = packet["fileCatalog"].clone();
        f.manifest["priorProposals"] = packet["priorProposals"].clone();
        for row in packet["priorProposals"].as_array().unwrap() {
            let id = field(row, "id")?.to_string();
            if !f.inputs.contains(&id) {
                f.inputs.push(id)
            }
        }
        let prompt_id = format!("input-{k}");
        self.remember(
            prompt_id.clone(),
            Item {
                author: who.to_owned(),
                scope: scope.to_owned(),
                kind: "request".into(),
                seq: self.seq,
                time: now(),
                data: user,
                version: 1,
                topic: prompt_id,
                deps: vec![],
                via: vec![],
                active: true,
                late: false,
                path: None,
            },
        )?;
        // Omission reasons are retained in the local manifest only.
        packet.as_object_mut().unwrap().remove("omitted");
        ensure!(
            serde_json::to_vec(&packet)?.len() <= budget.saturating_mul(3) + 8192,
            "request metadata over limit"
        );
        Ok(packet)
    }
    #[cfg(any(feature = "online", test))]
    pub fn invoke(&mut self, home: &Path, ticket: &str, mut command: V) -> Result<V> {
        let (who, scope) = self.active_ticket(ticket)?;
        let (who, scope) = (who.to_owned(), scope.to_owned());
        ensure!(command.is_object(), "expected action object");
        if let Some(s) = command.get("scope") {
            ensure!(s == &scope, "different execution scope")
        }
        command["scope"] = json!(scope);
        command["ticket"] = json!(ticket);
        let op = field(&command, "op")?.to_string();
        match op.as_str() {
            "invalid_arguments" => anyhow::bail!(
                "invalid tool arguments, nothing applied. Use next.propose for files with raw text."
            ),
            "catalog" => self.catalog(ticket, &command),
            "read_file" => {
                let path = field(&command, "path")?;
                if let Some(chosen) = self.chosen.get(path) {
                    let route = self
                        .visible(&who, &scope, &chosen.item)
                        .context("unshared file")?;
                    let f = self.flights.get_mut(ticket).unwrap();
                    trace_input(f, "read", &chosen.item);
                    if !f.inputs.contains(&chosen.item) {
                        f.inputs.push(chosen.item.clone());
                    }
                    if !route.is_empty() {
                        ensure!(
                            self.items[&chosen.item].data.bytes <= self.links[&route].cap,
                            "read limit exceeded"
                        );
                        f.via.push(route);
                    }
                }
                document_page(self.files(home, &who, &scope, path)?, &command)
            }
            "read_item" => {
                let key = field(&command, "id")?;
                let doc = self.read_item(home, &who, &scope, key)?;
                let route = self.visible(&who, &scope, key).context("expired")?;
                let cap = self.links.get(&route).map_or(usize::MAX, |r| r.cap);
                ensure!(
                    doc["text"].as_str().context("document")?.len() <= cap,
                    "read limit exceeded"
                );
                let f = self.flights.get_mut(ticket).unwrap();
                trace_input(f, "read", key);
                if !f.inputs.iter().any(|x| x == key) {
                    f.inputs.push(key.to_owned());
                }
                if !route.is_empty() {
                    f.via.push(route);
                }
                document_page(doc, &command)
            }
            "create_session" | "activate" | "suspend" | "resume" | "assign" | "unassign"
            | "connect" | "disconnect" | "subscribe" | "share_context" | "grant" | "revoke"
            | "delegate" | "handoff" | "restrict" | "redirect" | "adopt" | "release"
            | "compress" | "post" | "ack" | "verify" | "propose" => {
                if (op == "propose" || op == "post") && command.get("id").is_none() {
                    command["id"] = json!(format!("item-{}", self.seq + 1));
                }
                command.as_object_mut().unwrap().remove("key");
                let result = self.execute(home, &who, &command)?;
                if op == "adopt" {
                    trace_input(
                        self.flights.get_mut(ticket).unwrap(),
                        "adopt",
                        field(&command, "id")?,
                    );
                }
                Ok(result)
            }
            _ => bail!("operation not exposed"),
        }
    }
    #[cfg(any(feature = "online", test))]
    pub fn record(&mut self, home: &Path, ticket: &str, result: &V) -> Result<V> {
        let calls = result["calls"].as_array().context("calls")?;
        let mut receipts = vec![];
        let mut ids = Set::new();
        let reads = calls
            .iter()
            .filter(|x| {
                matches!(
                    x["command"]["op"].as_str(),
                    Some("read_item" | "read_file" | "catalog")
                )
            })
            .count();
        let space = self
            .flights
            .get(ticket)
            .and_then(|f| f.manifest["budgetBytes"].as_u64())
            .unwrap_or(16384) as usize;
        let share = (space / 2 / reads.max(1)).clamp(4, 4096);
        ensure!(calls.len() <= 16, "too many operations");
        for call in calls {
            let call_id = field(call, "id")?;
            ensure!(ids.insert(call_id), "duplicate tool call");
            if self.active_ticket(ticket).is_err() {
                receipts.push(json!({"call":call_id,"error":"stale"}));
                continue;
            }
            let cmd = &call["command"];
            let mut next = cmd.clone();
            if matches!(
                cmd["op"].as_str(),
                Some("read_file" | "read_item" | "catalog")
            ) && share < 4096
            {
                let requested = cmd.get("bytes").and_then(V::as_u64).unwrap_or(4096);
                if requested <= 4096 && requested > share as u64 {
                    next["bytes"] = json!(share);
                }
            }
            match self.invoke(home, ticket, next) {
                Ok(data) => {
                    receipts.push(json!({"call":call_id,"command":cmd["op"],"result":data}))
                }
                Err(e) => {
                    // All calls in one model response form one transaction. Reload the locked,
                    // pre-call snapshot on failure. No partial edits or sensitive results escape.
                    *self = load(home)?;
                    self.active_ticket(ticket)?;
                    receipts.clear();
                    let reason = if e.downcast_ref::<std::io::Error>().is_some() {
                        "local storage unavailable".to_owned()
                    } else {
                        e.to_string()
                    };
                    receipts.push(json!({"call":call_id,"command":cmd["op"],"error":reason,"rolledBack":true}));
                    break;
                }
            }
        }
        let receipt_kind = if !receipts.is_empty()
            && result["text"].as_str().unwrap_or("").trim().is_empty()
            && receipts.iter().all(|r| {
                r["command"] == "propose"
                    && r["result"]["result"]["id"].is_string()
                    && r["result"]["result"]["late"] == false
            }) {
            "proposal_ok"
        } else if !receipts.is_empty() {
            "carry"
        } else {
            "text"
        };
        let mut compact = json!({"assistant":result["text"],"tools":receipts});
        if self.active_ticket(ticket).is_err() && !calls.is_empty() {
            // A late proposal is retained for manual inspection only. It never runs as a tool.
            compact["unexecuted"] = json!(
                calls
                    .iter()
                    .filter(|call| receipts
                        .iter()
                        .any(|r| r["call"] == call["id"] && r["error"] == "stale"))
                    .collect::<Vec<_>>()
            );
        }
        let message = if receipts.is_empty() {
            field(result, "text")?.to_owned()
        } else {
            serde_json::to_string(&compact)?
        };
        let proof = json!({"model":result["model"],"requestSHA256":result["requestSHA256"],"response":result["response"],
            "completed":result["completed"],"elapsedUs":result["elapsedUs"],"headersUs":result["headersUs"],"streamUs":result["streamUs"],"events":result["events"],
            "inputTokens":result["usage"]["input_tokens"],"cached":result["usage"]["input_tokens_details"]["cached_tokens"],"outputTokens":result["usage"]["output_tokens"]});
        let id = format!("result-{ticket}");
        let done = self.execute(
            home,
            USER,
            &json!({"op":"finish","ticket":ticket,"text":message,"id":id,"transport":proof}),
        )?;
        self.flights.get_mut(ticket).unwrap().manifest["receipt"] = json!(receipt_kind);
        Ok(
            json!({"ticket":ticket,"answer":id,"late":done["result"]["late"],"tools":receipts,"text":result["text"],"transport":proof}),
        )
    }
    #[cfg(any(feature = "online", test))]
    fn catalog(&mut self, ticket: &str, cmd: &V) -> Result<V> {
        let (who, scope) = self.active_ticket(ticket)?;
        self.right(who, scope, "read")?;
        let start = cmd["after"].as_str().unwrap_or("");
        let cap = positive(cmd, "bytes", 3072, 4096)? as usize;
        let cutoff = cmd["through"].as_u64().unwrap_or(self.seq).min(self.seq);
        let mut rows = vec![];
        let mut deps = vec![];
        let mut used = 0;
        let mut more = false;
        let mut per_link: Map<String, usize> = Map::new();
        for (id, item) in self
            .items
            .range::<str, _>((std::ops::Bound::Excluded(start), std::ops::Bound::Unbounded))
        {
            if item.seq > cutoff
                || item.kind != "artifact"
                || cmd["path"]
                    .as_str()
                    .is_some_and(|p| item.path.as_deref() != Some(p))
            {
                continue;
            }
            let Some(route) = self.visible(who, scope, id) else {
                continue;
            };
            let row = json!({"id":id,"path":item.path,"sha256":item.data.sha,"bytes":item.data.bytes,"version":item.version});
            let cost = serde_json::to_vec(&row)?.len() + 1;
            if !route.is_empty() {
                let spend = per_link.entry(route.clone()).or_default();
                if cost > self.links[&route].cap {
                    continue;
                }
                if *spend + cost > self.links[&route].cap {
                    more = true;
                    break;
                }
                *spend += cost;
            }
            if cost + used > cap {
                ensure!(!rows.is_empty(), "increase catalog page size");
                more = true;
                break;
            }
            used += cost;
            rows.push(row);
            deps.push((id.clone(), route));
        }
        let after = more.then(|| deps.last().unwrap().0.clone());
        let f = self.flights.get_mut(ticket).unwrap();
        for (id, via) in deps {
            trace_input(f, "catalog", &id);
            if !f.inputs.contains(&id) {
                f.inputs.push(id);
            }
            if !via.is_empty() && !f.via.contains(&via) {
                f.via.push(via);
            }
        }
        Ok(json!({"entries":rows,"after":after,"through":cutoff}))
    }
    pub fn candidate_list(&self) -> V {
        json!(self.items.iter().filter(|(_,i)|i.kind=="artifact").map(|(k,n)|json!({"id":k,"author":n.author,"scope":n.scope,"path":n.path,"sha256":n.data.sha,"valid":self.valid_item(k)})).collect::<Vec<_>>())
    }
}

// Audit exposure separately from actual reads and selection. All exposure
// still participates in the conservative revocation check through Flight::inputs.
#[cfg(any(feature = "online", test))]
fn trace_input(f: &mut Flight, kind: &str, id: &str) {
    let list = &mut f.manifest["toolsAccess"][kind];
    if !list.is_array() {
        *list = json!([]);
    }
    let a = list.as_array_mut().unwrap();
    if !a.iter().any(|v| v == id) {
        a.push(json!(id));
    }
}
/// Split one authorized UTF-8 document into bounded, digest-pinned tool receipts.
/// Permission checks and the full-object relation cap must run before this function.
#[cfg(any(feature = "online", test))]
fn document_page(mut doc: V, cmd: &V) -> Result<V> {
    let offset = match cmd.get("offset") {
        None => 0,
        Some(v) => usize::try_from(v.as_u64().context("invalid byte offset")?)?,
    };
    let size = positive(cmd, "bytes", 4096, 4096)? as usize;
    let sha = field(&doc, "sha256")?;
    if offset != 0 || cmd.get("sha256").is_some() {
        ensure!(
            cmd["sha256"].as_str() == Some(sha),
            "document changed, re-read first page"
        );
    }
    if doc.get("text").is_none() {
        ensure!(offset == 0, "missing document");
        return Ok(doc);
    }
    let body = doc["text"].as_str().context("missing text")?;
    let total = body.len();
    if offset == 0 && total <= size {
        return Ok(doc);
    }
    ensure!(
        offset < total && body.is_char_boundary(offset),
        "invalid UTF-8 offset"
    );
    let mut end = offset.saturating_add(size).min(total);
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    ensure!(end > offset, "increase byte limit for one UTF-8 character");
    let text = body[offset..end].to_owned();
    doc["text"] = json!(text);
    doc["offset"] = json!(offset);
    doc["totalBytes"] = json!(total);
    doc["nextOffset"] = json!((end < total).then_some(end));
    if end < total {
        doc["continue"] =
            json!("续读时保留原命令，加上 offset=nextOffset 和原 sha256；bytes 可选，1 到 4096。");
    }
    Ok(doc)
}

#[cfg(test)]
#[test]
fn atlas_cursor_checks_utf8_and_stale_versions() {
    let text = format!("{}文🚚", "A".repeat(4095));
    let doc = json!({"sha256":"a","text":text});
    let first = document_page(doc.clone(), &json!({})).unwrap();
    assert_eq!(first["nextOffset"], 4095);
    let last = document_page(doc.clone(), &json!({"offset":4095,"sha256":"a"})).unwrap();
    assert_eq!(last["text"], "文🚚");
    assert!(last["nextOffset"].is_null());
    for cmd in [
        json!({"offset":4095}),
        json!({"offset":4095,"sha256":"b"}),
        json!({"offset":4095,"bytes":2,"sha256":"a"}),
        json!({"offset":4096,"sha256":"a"}),
        json!({"offset":99999,"sha256":"a"}),
        json!({"bytes":0}),
        json!({"offset":-1}),
        json!({"bytes":4100}),
    ] {
        assert!(document_page(doc.clone(), &cmd).is_err(), "{cmd}");
    }
    let empty = json!({"text":"","sha256":"empty"});
    assert_eq!(empty, document_page(empty.clone(), &json!({})).unwrap());
}
