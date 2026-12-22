use super::*;
impl Board {
    pub fn quarantined(&self, home: &Path, k: &str) -> Result<V> {
        let i = self.items.get(k).context("unknown item")?;
        ensure!(i.late && self.valid_item(k), "late evidence unavailable");
        Ok(
            json!({"id":k,"scope":i.scope,"sha256":i.data.sha,"text":String::from_utf8(get(home,&i.data)?)?}),
        )
    }
    /// Claim happens under the writer lock, immediately before a request. Observing never spends quota.
    pub fn due(&self) -> Vec<V> {
        let mut jobs = vec![];
        let mut seen = Set::new();
        for (link, rule) in &self.rules {
            if !self.link_ok(link) {
                continue;
            }
            let r = &self.links[link];
            let a = &self.areas[&r.dest];
            let used = self
                .mail
                .values()
                .filter(|d| d.link == *link && d.states.contains_key("activated"))
                .count();
            if used >= rule["limit"].as_u64().unwrap_or(1) as usize
                || !self.sessions[&r.dst].active
                || !self.allowed(&r.dst, &r.dest, "request")
                || a.gate == "hold"
                || a.gate == "evidence"
                    && !self.allowed(&r.dst, &r.dest, "inspect")
                    && !self.allowed(&r.dst, &r.dest, "decide")
                    && !self.allowed(&r.dst, &r.dest, "review")
                || a.used >= a.limit - if a.rev == 1 { a.reserve } else { 0 }
                || self.flights.values().any(|f| {
                    f.status == "running"
                        && f.scope == r.dest
                        && f.session == r.dst
                        && self.current(f)
                })
            {
                continue;
            }
            if let Some((mid, m)) = self
                .mail
                .iter()
                .filter(|(_, d)| {
                    d.link == *link
                        && !d.states.contains_key("activated")
                        && self.valid_item(&d.item)
                })
                .min_by_key(|(_, d)| d.seq)
                && seen.insert((&r.dst, &r.dest))
            {
                jobs.push(json!({"session":r.dst,"scope":r.dest,"trigger":mid,"pull":[m.item],"rounds":1,"prompt":rule["prompt"],"order":m.seq}));
            }
        }
        jobs.sort_by_key(|v| v["order"].as_u64());
        jobs.truncate(4);
        jobs
    }
    pub(super) fn manage(&mut self, home: &Path, actor: &str, op: &str, v: &V) -> Result<V> {
        let k = id(v, "id")?;
        match op {
            "watch" | "unwatch" => {
                ensure!(actor == USER, "owner sets automatic request budget");
                let l = self.links.get(&k).context("relation missing")?;
                if op == "watch" {
                    ensure!(
                        l.enabled && l.wake && l.mode != "pull" && self.link_ok(&k),
                        "requires live wake relation"
                    );
                    let limit = positive(v, "limit", 1, 64)?;
                    self.rules.insert(
                        k.clone(),
                        json!({"prompt":bounded(field(v,"prompt")?)?,"limit":limit}),
                    );
                } else {
                    self.rules.remove(&k);
                }
                Ok(json!({"id":k}))
            }
            "salvage" => {
                ensure!(actor == USER, "manual late result review required");
                let from = field(v, "from")?;
                let item = self.items.get(from).context("missing original")?.clone();
                ensure!(
                    item.late && item.data.sha == field(v, "sha256")? && self.valid_item(from),
                    "late evidence invalid"
                );
                let data = get(home, &item.data)?;
                let part = field(v, "excerpt")?;
                ensure!(
                    std::str::from_utf8(&data)?.contains(part),
                    "excerpt not present"
                );
                let blob = put(home, part.as_bytes())?;
                let session = field(v, "session")?;
                self.right(session, &item.scope, "read")?;
                self.remember(
                    k.clone(),
                    Item {
                        author: session.into(),
                        scope: item.scope,
                        kind: "fact".into(),
                        seq: self.seq,
                        time: now(),
                        data: blob,
                        version: 1,
                        topic: k,
                        deps: vec![from.into()],
                        via: vec![],
                        active: true,
                        late: false,
                        path: None,
                    },
                )
            }
            "compress" => {
                let scope = field(v, "scope")?;
                let who = if actor == USER {
                    field(v, "session")?
                } else {
                    actor
                };
                self.right(who, scope, "post")?;
                let deps = words(v, "deps")?;
                ensure!(!deps.is_empty() && deps.len() <= 16, "1..16 source items");
                let limit = positive(v, "bytes", 1536, 2048)? as usize;
                let per = limit / deps.len();
                let mut text = String::new();
                let mut via = vec![];
                for src in &deps {
                    let r = self.visible(who, scope, src).context("unreadable source")?;
                    let mut cap = per;
                    if !r.is_empty() {
                        cap = cap.min(self.links[&r].cap);
                        via.push(r)
                    }
                    let doc = &self.items[src];
                    let raw = get(home, &doc.data)?;
                    let s = std::str::from_utf8(&raw)?;
                    let prefix = format!("[{src} v{}] ", doc.version);
                    ensure!(cap > prefix.len() + 4, "summary limit too small");
                    let space = cap - prefix.len() - 4;
                    text.push_str(&prefix);
                    text.push_str(&s[..s.floor_char_boundary(space)]);
                    if s.len() > space {
                        text.push('…');
                    }
                    text.push('\n');
                }
                if let Some(t) = v["ticket"].as_str() {
                    ensure!(self.active_ticket(t)? == (who, scope), "wrong scope");
                }
                let data = put(home, text.as_bytes())?;
                self.remember(
                    k.clone(),
                    Item {
                        author: who.into(),
                        scope: scope.into(),
                        kind: "summary".into(),
                        seq: self.seq,
                        time: now(),
                        data,
                        version: 1,
                        topic: k,
                        deps,
                        via,
                        active: true,
                        late: false,
                        path: None,
                    },
                )
            }
            _ => bail!("unsupported rule"),
        }
    }
}
