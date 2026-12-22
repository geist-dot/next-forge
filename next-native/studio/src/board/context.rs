use super::*;
impl Board {
    pub(super) fn link_ok(&self, id: &str) -> bool {
        self.links.get(id).is_some_and(|l| {
            l.enabled
                && l.authority.as_ref().is_none_or(|g| self.grant_ok(g))
                && self.allowed(&l.dst, &l.dest, "read")
        })
    }
    pub(super) fn valid_item(&self, key: &str) -> bool {
        self.valid_cached(key, &mut Set::new())
    }
    // A proof is reused only within one immutable view. No cache survives revocation.
    fn valid_cached<'a>(&'a self, key: &'a str, known: &mut Set<&'a str>) -> bool {
        let mut seen = Set::new();
        let mut stack = vec![key];
        while let Some(k) = stack.pop() {
            if known.contains(k) || !seen.insert(k) {
                continue;
            }
            let Some(i) = self.items.get(k) else {
                return false;
            };
            if !i.active || !i.via.iter().all(|x| self.link_ok(x)) {
                return false;
            }
            stack.extend(i.deps.iter().map(String::as_str));
        }
        known.extend(seen);
        true
    }
    fn matches(&self, k: &str, i: &str) -> bool {
        let r = &self.links[k];
        let n = &self.items[i];
        r.scope == n.scope
            && r.src == n.author
            && n.seq >= r.since
            && (r.pick.contains(i) || r.kinds.contains(&n.kind) && !n.late)
    }
    pub(super) fn visible(&self, user: &str, scope: &str, i: &str) -> Option<String> {
        self.visible_cached(user, scope, i, &mut Set::new())
    }
    fn visible_cached<'a>(
        &'a self,
        user: &str,
        scope: &str,
        i: &'a str,
        known: &mut Set<&'a str>,
    ) -> Option<String> {
        let n = self.items.get(i)?;
        if !self.valid_cached(i, known) || !self.allowed(user, scope, "read") {
            return None;
        }
        if n.author == user && n.scope == scope && !n.late {
            return Some(String::new());
        }
        self.links
            .iter()
            .find(|(k, r)| {
                r.dst == user && r.dest == scope && self.link_ok(k) && self.matches(k, i)
            })
            .map(|(k, _)| k.clone())
    }
    pub(super) fn deliver(&mut self, k: &str, i: &str) -> bool {
        if !self.link_ok(k) || !self.matches(k, i) || !self.valid_item(i) {
            return false;
        }
        let l = &self.links[k];
        let mut states = Map::new();
        states.insert(
            if l.mode == "now" {
                "delivered"
            } else {
                "queued"
            }
            .into(),
            self.seq,
        );
        self.mail.entry(format!("{k}/{i}")).or_insert(Delivery {
            link: k.into(),
            item: i.into(),
            seq: self.seq,
            states,
        });
        if l.wake && l.mode != "pull" {
            let ok = l.issuer == USER || self.allowed(&l.issuer, &l.scope, "activate");
            if ok {
                let s = self.sessions.get_mut(&l.dst).unwrap();
                if !s.active {
                    s.active = true;
                    s.epoch += 1;
                }
            }
        }
        true
    }
    fn status_for(&mut self, id: &str, kind: &str) {
        if let Some(m) = self.mail.get_mut(id) {
            m.states.entry(kind.to_owned()).or_insert(self.seq);
        }
    }
    pub(super) fn remember(&mut self, id: String, item: Item) -> Result<V> {
        ensure!(!self.items.contains_key(&id), "duplicate item");
        let response =
            json!({"id":id,"sha256":item.data.sha,"version":item.version,"late":item.late});
        let announce = !item.late;
        self.items.insert(id.clone(), item);
        if announce {
            let links = self.links.keys().cloned().collect::<Vec<_>>();
            for k in links {
                self.deliver(&k, &id);
            }
        }
        Ok(response)
    }
    pub fn read_item(&self, home: &Path, who: &str, scope: &str, id: &str) -> Result<V> {
        self.right(who, scope, "read")?;
        let route = self.visible(who, scope, id).context("not visible")?;
        if let Some(edge) = self.links.get(&route) {
            ensure!(self.items[id].data.bytes <= edge.cap, "read limit exceeded");
        }
        let i = &self.items[id];
        let bytes = get(home, &i.data)?;
        Ok(
            json!({"id":id,"from":i.author,"kind":i.kind,"version":i.version,"sha256":i.data.sha,"text":std::str::from_utf8(&bytes)?}),
        )
    }
    pub fn assemble(
        &self,
        home: &Path,
        user: &str,
        scope: &str,
        budget: usize,
        pull: &[String],
    ) -> Result<V> {
        self.assemble_for(home, user, scope, budget, pull, None)
    }
    fn assemble_for(
        &self,
        home: &Path,
        user: &str,
        scope: &str,
        budget: usize,
        pull: &[String],
        current_prompt: Option<&str>,
    ) -> Result<V> {
        ensure!(
            (256..=262144).contains(&budget),
            "context budget outside 256..262144"
        );
        let actor = self.sid(user)?;
        self.right(user, scope, "request")?;
        self.right(user, scope, "read")?;
        let duty = self.duty(user, scope)?;
        let requested = pull.iter().chain(&duty.required).collect::<Set<_>>();
        let identity = &self.identities[&actor.identity];
        ensure!(
            hash(&identity.prompt) == identity.digest,
            "identity corrupted"
        );
        let area = self.area(scope)?;
        let grants = self.witness(user, scope);
        let rights = grants
            .iter()
            .flat_map(|k| self.grants[k].rights.iter())
            .collect::<Set<_>>();
        let header = json!({"identity":actor.identity,"version":identity.version,"identitySha256":identity.digest,
            "session":user,"scope":scope,"revision":area.rev,"duty":duty.brief,"required":duty.required,"permissions":rights,
            "grants":grants,"gate":area.gate,"constraints":area.constraints,"directive":area.directive,"files":area.files,"decisionHolder":area.lead});
        let fixed = identity.prompt.len() + area.goal.len() + serde_json::to_vec(&header)?.len();
        ensure!(fixed <= budget, "required context exceeds budget");
        let mut bytes = fixed;
        let mut included = vec![];
        let mut omitted = vec![];
        let mut refs = vec![];
        let mut spent: Map<String, usize> = Map::new();
        let mut unique = Set::new();
        let mut options = vec![];
        for &k in &requested {
            ensure!(
                self.visible(user, scope, k).is_some(),
                "requested evidence unavailable"
            )
        }
        let mut candidates = Set::new();
        for (id, n) in &self.items {
            if n.scope == scope && n.author == user {
                candidates.insert(id);
            }
        }
        for mail in self.mail.values() {
            let link = &self.links[&mail.link];
            if link.dst == user && link.dest == scope {
                candidates.insert(&mail.item);
            }
        }
        let mut conflicts: Map<&str, Vec<&String>> = Map::new();
        let mut direct = Set::new();
        for &k in &requested {
            direct.extend(self.items[k].deps.iter());
        }
        let latest = self
            .flights
            .iter()
            .filter(|(_, f)| f.session == user && f.scope == scope && f.status == "completed")
            .max_by_key(|(_, f)| f.seq)
            .map(|(k, _)| format!("result-{k}"));
        let mut known = Set::new();
        for id in candidates {
            let n = &self.items[id];
            let Some(via) = self.visible_cached(user, scope, id, &mut known) else {
                omitted.push(json!({"id":id,"why":"inactive_or_revoked"}));
                continue;
            };
            if n.kind == "decision" {
                conflicts.entry(&n.topic).or_default().push(id);
            }
            let demand = requested.contains(id);
            if !demand
                && via.is_empty()
                && n.kind == "request"
                && current_prompt == Some(n.data.sha.as_str())
            {
                omitted.push(json!({"id":id,"why":"current_prompt"}));
                continue;
            }
            let p = match n.kind.as_str() {
                "decision" => 0,
                "risk" | "review" => 1,
                "summary" | "plan" | "question" => 2,
                "answer" | "test" | "progress" => 3,
                _ => 4,
            };
            let latest_result = latest.as_ref() == Some(id);
            if current_prompt.is_some()
                && via.is_empty()
                && !demand
                && !latest_result
                && n.kind == "answer"
                && id
                    .strip_prefix("result-")
                    .and_then(|k| self.flights.get(k))
                    .is_some_and(|f| f.manifest["receipt"] == "proposal_ok")
            {
                omitted.push(json!({"id":id,"why":"represented_by_artifact"}));
                continue;
            }
            let rank = self.links.get(&via).map_or(3, |r| r.priority);
            let priority = if demand {
                0
            } else if latest_result || direct.contains(id) {
                1
            } else {
                p + 2
            };
            options.push((
                priority,
                std::cmp::Reverse(rank),
                std::cmp::Reverse(n.seq),
                id,
                via,
                demand,
                latest_result,
            ));
        }
        conflicts.retain(|_, ids| {
            ids.len() > 1
                && ids
                    .iter()
                    .map(|key| &self.items[*key].data.sha)
                    .collect::<Set<_>>()
                    .len()
                    > 1
        });
        options.sort();
        let mut versions = Map::new();
        for (_, _, _, id, via, demand, latest_result) in options {
            let n = &self.items[id];
            // Keep a bounded working set of recent, local alternatives per path.
            // Pins, direct evidence, adopted versions and other authors are never pruned here.
            if current_prompt.is_some()
                && !demand
                && via.is_empty()
                && n.kind == "artifact"
                && !direct.contains(id)
                && let Some(path) = &n.path
                && self.chosen.get(path).is_none_or(|s| s.item != *id)
            {
                let count = versions.entry(path).or_insert(0);
                if *count >= 4 {
                    omitted.push(json!({"id":id,"why":"older_version_in_catalog"}));
                    continue;
                }
                *count += 1;
            }
            let edge = self.links.get(&via);
            let limit = edge.map_or(budget, |l| l.cap);
            let remaining = limit.saturating_sub(*spent.get(&via).unwrap_or(&0));
            let reference = json!({"id":id,"from":n.author,"kind":n.kind,"version":n.version,
                "sha256":n.data.sha,"length":n.data.bytes,"sourceScope":n.scope,"route":via,
                "uri":format!("next://document/{id}/{}",n.data.sha)});
            if !demand
                && !latest_result
                && (edge.is_some_and(|l| l.mode == "pull")
                    || n.data.bytes > 2048
                    || n.kind == "review"
                    || n.kind == "artifact"
                    || (current_prompt.is_some() && n.kind == "request" && via.is_empty())
                    || n.kind == "source")
            {
                let why = if edge.is_some_and(|l| l.mode == "pull") {
                    "pull"
                } else {
                    "reference_only"
                };
                let cost = serde_json::to_vec(&reference)?.len();
                if why != "pull" && cost + bytes <= budget && cost <= remaining {
                    bytes += cost;
                    *spent.entry(via).or_default() += cost;
                    refs.push(reference);
                }
                omitted.push(json!({"id":id,"why":why}));
                continue;
            }
            let handover = current_prompt.is_some()
                && latest_result
                && id
                    .strip_prefix("result-")
                    .and_then(|k| self.flights.get(k))
                    .is_some_and(|f| f.manifest["receipt"] == "carry");
            let stamp = (&n.data.sha, &n.author, &n.kind);
            if !demand && !handover && unique.contains(&stamp) {
                omitted.push(json!({"id":id,"why":"duplicate"}));
                continue;
            }
            if n.data.bytes > remaining || n.data.bytes + bytes > budget {
                ensure!(
                    !handover,
                    "last tool receipt {id} requires more context; use larger budget or smaller page"
                );
                ensure!(!demand, "requested material exceeds budget");
                omitted.push(json!({"id":id,"why":"budget"}));
                continue;
            }
            let mut row = reference;
            let data = get(home, &n.data)?;
            row["text"] = json!(std::str::from_utf8(&data)?);
            let cost = serde_json::to_vec(&row)?.len();
            if cost > remaining || bytes + cost > budget {
                ensure!(
                    !handover,
                    "last tool receipt {id} requires more context; use larger budget or smaller page"
                );
                ensure!(!demand, "requested material exceeds budget");
                omitted.push(json!({"id":id,"why":"budget"}));
                continue;
            }
            unique.insert(stamp);
            bytes += cost;
            *spent.entry(via).or_default() += cost;
            included.push(row);
        }
        Ok(
            json!({"header":header,"instructions":identity.prompt,"goal":area.goal,"included":included,"references":refs,"omitted":omitted,
            "decisionConflicts":conflicts,"budgetBytes":budget,"materialBytes":bytes,"through":self.seq}),
        )
    }
    pub(super) fn current(&self, f: &Flight) -> bool {
        let mut known = Set::new();
        let a = &self.areas[&f.scope];
        let w = &self.sessions[&f.session];
        w.active
            && w.epoch == f.epoch
            && a.rev == f.rev
            && self.grant_ok(&f.grant)
            && self
                .duty(&f.session, &f.scope)
                .is_ok_and(|d| d.epoch == f.duty)
            && f.via.iter().all(|r| self.link_ok(r))
            && f.manifest["header"]["grants"]
                .as_array()
                .is_some_and(|gs| gs.iter().all(|g| self.grant_ok(g.as_str().unwrap_or(""))))
            && f.inputs.iter().all(|i| {
                self.visible_cached(&f.session, &f.scope, i, &mut known)
                    .is_some()
            })
            && f.manifest["header"]["permissions"]
                .as_array()
                .is_some_and(|rs| {
                    rs.iter()
                        .all(|r| self.allowed(&f.session, &f.scope, r.as_str().unwrap_or("")))
                })
    }
    pub fn active_ticket(&self, t: &str) -> Result<(&str, &str)> {
        let f = self.flights.get(t).context("unknown ticket")?;
        ensure!(
            f.status == "running" && self.current(f),
            "ticket revoked or superseded"
        );
        Ok((&f.session, &f.scope))
    }
    fn post(&mut self, home: &Path, actor: &str, v: &V) -> Result<V> {
        let who = if actor == USER {
            field(v, "session")?
        } else {
            actor
        };
        let scope = field(v, "scope")?;
        let kind = field(v, "kind")?;
        ensure!(
            TYPES.contains(&kind) && kind != "artifact" && kind != "test",
            "invalid message kind"
        );
        let right = match kind {
            "risk" | "review" => "review",
            "decision" => "decide",
            _ => "post",
        };
        self.right(who, scope, right)?;
        let key = id(v, "id")?;
        if right == "decide" {
            ensure!(
                self.area(scope)?.lead.as_deref().is_none_or(|s| s == who),
                "not decision owner"
            )
        }
        let mut deps = words(v, "deps")?;
        let mut via = vec![];
        if let Some(t) = v["ticket"].as_str() {
            ensure!(self.active_ticket(t)? == (who, scope), "wrong ticket");
            let f = &self.flights[t];
            deps.extend_from_slice(&f.inputs);
            via.extend_from_slice(&f.via);
        }
        let mut version = 1;
        let topic = if v.get("topic").is_some() {
            id(v, "topic")?
        } else {
            key.clone()
        };
        if let Some((old, item)) = self.items.iter().find(|(_, n)| {
            n.active && n.scope == scope && n.author == who && n.topic == topic && n.kind == kind
        }) {
            ensure!(
                v["replaces"] == old.as_str(),
                "conflicting version, supply replaces"
            );
            version = item.version + 1;
            let old = old.clone();
            // A replacement is versioned independently. Preserve the original authorization
            // and upstream evidence without creating a dependency on an invalidated item.
            if deps.contains(&old) {
                deps.retain(|k| k != &old);
                deps.extend(item.deps.iter().cloned());
                via.extend(item.via.iter().cloned());
            }
            self.items.get_mut(&old).unwrap().active = false;
        } else {
            ensure!(v.get("replaces").is_none(), "stale replacement");
        }
        deps.sort();
        deps.dedup();
        for dep in &deps {
            let route = self
                .visible(who, scope, dep)
                .context("invisible dependency")?;
            if !route.is_empty() {
                via.push(route)
            }
        }
        let text = field(v, "text")?;
        let data = put(home, text.as_bytes())?;
        if data.bytes > 2048 || kind == "review" {
            let path = home.join("documents").join(format!("{}.md", data.sha));
            if !path.try_exists()? {
                atomic(&path, text.as_bytes())?
            }
        }
        if kind == "risk" && self.areas[scope].review_on_risk && self.areas[scope].gate == "open" {
            let a = self.areas.get_mut(scope).unwrap();
            a.rev += 1;
            a.gate = "evidence".into();
            self.proof.remove(scope);
        }
        self.remember(
            key,
            Item {
                author: who.into(),
                scope: scope.into(),
                kind: kind.into(),
                seq: self.seq,
                time: now(),
                data,
                version,
                topic,
                deps,
                via,
                active: true,
                late: false,
                path: None,
            },
        )
    }

    pub(super) fn communication(&mut self, home: &Path, actor: &str, op: &str, v: &V) -> Result<V> {
        match op {
            "post" => self.post(home, actor, v),
            "ack" => {
                let mid = field(v, "message")?;
                let m = self.mail.get(mid).context("unknown receipt")?;
                let r = &self.links[&m.link];
                ensure!(actor == USER || actor == r.dst, "wrong recipient");
                ensure!(
                    actor == USER || v.get("scope").is_none() || v["scope"] == r.dest,
                    "receipt outside scope"
                );
                ensure!(
                    self.link_ok(&m.link) && self.valid_item(&m.item),
                    "delivery expired"
                );
                let stage = field(v, "stage")?;
                ensure!(
                    ["read", "understood", "adopted", "executed", "declined"].contains(&stage),
                    "invalid receipt"
                );
                if stage == "executed" {
                    ensure!(m.states.contains_key("adopted"), "adoption required");
                    let evidence = field(v, "evidence")?;
                    ensure!(
                        self.items.get(evidence).is_some_and(|x| x.author == r.dst
                            && x.scope == r.dest
                            && x.seq > m.seq
                            && x.deps.contains(&m.item))
                            && self.valid_item(evidence),
                        "execution needs evidence"
                    );
                }
                self.status_for(mid, stage);
                Ok(json!({"id":mid,"stage":stage}))
            }
            "invalidate" => {
                let k = field(v, "id")?;
                let n = self.items.get_mut(k).context("not found")?;
                ensure!(actor == USER || actor == n.author, "not author");
                n.active = false;
                Ok(json!({"id":k}))
            }
            "start" => {
                let who = if actor == USER {
                    field(v, "session")?
                } else {
                    actor
                };
                let scope = field(v, "scope")?;
                let k = id(v, "id")?;
                ensure!(!self.flights.contains_key(&k), "duplicate ticket");
                let action = v["action"].as_str().unwrap_or("request");
                ensure!(["request", "inspect", "write"].contains(&action), "action");
                let grant = self.right(who, scope, action)?;
                let a = self.area(scope)?;
                ensure!(
                    a.gate == "open"
                        || a.gate == "evidence"
                            && (action == "inspect"
                                || action == "request"
                                    && (self.allowed(who, scope, "inspect")
                                        || self.allowed(who, scope, "review")
                                        || self.allowed(who, scope, "decide"))),
                    "scope held"
                );
                let pending: Vec<_> = self
                    .flights
                    .values()
                    .filter(|t| t.scope == scope && t.status == "running")
                    .collect();
                let active: Vec<_> = pending.iter().filter(|t| self.current(t)).collect();
                ensure!(
                    pending.len() < a.capacity as usize * 2
                        && active.len() < a.capacity as usize
                        && !active.iter().any(|t| t.session == who),
                    "scope busy"
                );
                ensure!(
                    a.used < a.limit - if a.rev == 1 { a.reserve } else { 0 },
                    "operation budget exhausted"
                );
                let budget = positive(v, "bytes", 16384, 262144)? as usize;
                let mut manifest = self.assemble_for(
                    home,
                    who,
                    scope,
                    budget,
                    &words(v, "pull")?,
                    v["currentPrompt"].as_str(),
                )?;
                let mut inputs = vec![];
                let mut via = vec![];
                for slot in ["included", "references"] {
                    for row in manifest[slot].as_array_mut().unwrap() {
                        inputs.push(field(row, "id")?.to_string());
                        if let Some(r) = row["route"].as_str().filter(|s| !s.is_empty()) {
                            via.push(r.to_string())
                        }
                        row.as_object_mut().unwrap().remove("text");
                    }
                }
                via.sort();
                via.dedup();
                let f = Flight {
                    session: who.into(),
                    scope: scope.into(),
                    rev: a.rev,
                    epoch: self.sessions[who].epoch,
                    duty: a.duties[who].epoch,
                    operation: action.into(),
                    grant,
                    seq: self.seq,
                    inputs,
                    via,
                    status: "running".into(),
                    manifest,
                };
                self.areas.get_mut(scope).unwrap().used += 1;
                for r in &f.via {
                    for item in &f.inputs {
                        self.status_for(&format!("{r}/{item}"), "delivered")
                    }
                }
                self.flights.insert(k.clone(), f);
                Ok(json!({"id":k}))
            }
            "abort" | "recover" => {
                ensure!(actor == USER, "only operator");
                let id = field(v, "id")?;
                let f = self.flights.get_mut(id).context("unknown flight")?;
                ensure!(f.status == "running", "already finished");
                f.status = if op == "recover" {
                    "unknown"
                } else {
                    "aborted"
                }
                .into();
                Ok(json!({"id":id,"status":f.status}))
            }
            "finish" => {
                ensure!(actor == USER, "transport only");
                let key = field(v, "ticket")?;
                let f = self.flights.get(key).context("unknown ticket")?.clone();
                ensure!(f.status == "running", "already applied");
                let late = !self.current(&f);
                let reply = field(v, "text")?;
                let data = put(home, reply.as_bytes())?;
                let id = id(v, "id")?;
                let saved = self.flights.get_mut(key).unwrap();
                saved.status = if late { "late" } else { "completed" }.into();
                if let Some(report) = v.get("transport") {
                    saved.manifest["transport"] = report.clone();
                    if report["completed"] == true {
                        for row in f.manifest["included"].as_array().unwrap() {
                            if let Some(r) = row["route"].as_str().filter(|s| !s.is_empty()) {
                                self.status_for(&format!("{r}/{}", field(row, "id")?), "received")
                            }
                        }
                    }
                }
                let kind = match f.operation.as_str() {
                    "inspect" => "fact",
                    "write" => "plan",
                    _ => "answer",
                };
                self.remember(
                    id.clone(),
                    Item {
                        author: f.session,
                        scope: f.scope,
                        kind: kind.into(),
                        seq: self.seq,
                        time: now(),
                        data,
                        version: 1,
                        topic: id,
                        deps: f.inputs,
                        via: f.via,
                        active: true,
                        late,
                        path: None,
                    },
                )
            }
            _ => bail!("unknown message operation"),
        }
    }
}
