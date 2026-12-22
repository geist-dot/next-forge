use super::*;
impl Board {
    fn detach(&mut self, scope: &str, who: &str) -> Result<()> {
        self.duty(who, scope)?;
        let a = self.areas.get_mut(scope).unwrap();
        let duty = a.duties.get_mut(who).unwrap();
        duty.active = false;
        duty.epoch += 1;
        if a.lead.as_deref() == Some(who) {
            a.lead = None
        }
        for g in self
            .grants
            .values_mut()
            .filter(|g| g.target == who && g.scope == scope)
        {
            g.valid = false
        }
        for r in self
            .links
            .values_mut()
            .filter(|r| (r.dst == who && r.dest == scope) || (r.src == who && r.scope == scope))
        {
            r.enabled = false
        }
        Ok(())
    }
    fn can_manage(&self, actor: &str, scope: &str) -> Result<()> {
        self.right(actor, scope, "decide")?;
        if actor != USER
            && let Some(s) = &self.area(scope)?.lead
        {
            ensure!(s == actor, "not current decision holder")
        }
        Ok(())
    }
    pub(super) fn control(&mut self, actor: &str, op: &str, v: &V) -> Result<V> {
        let own = actor == USER;
        match op {
            "identity" => {
                ensure!(own, "identity profiles are pinned by owner");
                let k = id(v, "id")?;
                ensure!(!self.identities.contains_key(&k), "immutable identity");
                let prompt = bounded(field(v, "prompt")?)?;
                let digest = hash(&prompt);
                self.identities.insert(
                    k.clone(),
                    Identity {
                        prompt,
                        digest: digest.clone(),
                        version: id(v, "version")?,
                    },
                );
                Ok(json!({"id":k,"sha256":digest}))
            }
            "create_session" => {
                if !own {
                    self.right(actor, field(v, "scope")?, "create")?;
                }
                let k = id(v, "id")?;
                let identity = id(v, "identity")?;
                ensure!(
                    self.identities.contains_key(&identity) && !self.sessions.contains_key(&k),
                    "missing identity or duplicate session"
                );
                self.sessions.insert(
                    k.clone(),
                    Session {
                        identity,
                        active: false,
                        epoch: 1,
                    },
                );
                Ok(json!({"id":k}))
            }
            "activate" | "resume" | "suspend" => {
                let who = field(v, "session")?;
                if !own {
                    let scope = field(v, "scope")?;
                    ensure!(
                        self.areas.iter().all(
                            |(k, a)| k == scope || !a.duties.get(who).is_some_and(|d| d.active)
                        ),
                        "cross-scope lifecycle requires owner"
                    );
                }
                if !own && who != actor {
                    let scope = field(v, "scope")?;
                    self.right(actor, scope, "activate")?;
                    self.duty(who, scope)?;
                }
                let s = self.sessions.get_mut(who).context("unknown session")?;
                let active = op != "suspend";
                if active != s.active {
                    s.active = active;
                    s.epoch += 1;
                }
                Ok(json!({"id":who,"active":active,"epoch":s.epoch}))
            }
            "scope" => {
                ensure!(own, "owner must set authority ceiling");
                let k = id(v, "id")?;
                ensure!(!self.areas.contains_key(&k), "duplicate scope");
                let ceiling: Set<_> = words(v, "ceiling")?.into_iter().collect();
                ensure!(
                    !ceiling.is_empty() && ceiling.iter().all(|x| RIGHTS.contains(&x.as_str())),
                    "explicit ceiling required"
                );
                let files: Set<_> = words(v, "files")?.into_iter().collect();
                let mut normalized = Set::new();
                for p in &files {
                    project::safe(p)?;
                    let path = p.to_lowercase();
                    ensure!(normalized.insert(path.clone()), "case alias in scope");
                    for existing in self
                        .base
                        .keys()
                        .filter(|q| *q != p)
                        .chain(self.areas.values().flat_map(|a| a.files.iter()))
                        .chain(files.iter().filter(|q| *q != p))
                    {
                        let other = existing.to_lowercase();
                        ensure!(
                            other != path
                                && !path.starts_with(&format!("{other}/"))
                                && !other.starts_with(&format!("{path}/")),
                            "overlapping write scopes or file paths"
                        );
                    }
                }
                let must = v
                    .get("tests")
                    .map(|x| serde_json::from_value(x.clone()))
                    .transpose()?
                    .unwrap_or_default();
                let limit = positive(v, "steps", 24, 10000)?;
                let reserve = v
                    .get("reserve")
                    .map(|x| x.as_u64().context("reserve"))
                    .transpose()?
                    .unwrap_or(2.min(limit - 1));
                ensure!(reserve < limit, "reserve exceeds limit");
                let a = Area {
                    directive: String::new(),
                    goal: bounded(field(v, "goal")?)?,
                    constraints: bounded(v["constraints"].as_str().unwrap_or(""))?,
                    ceiling,
                    files,
                    must,
                    gate: "open".into(),
                    rev: 1,
                    lead: None,
                    duties: Map::new(),
                    limit,
                    used: 0,
                    reserve,
                    capacity: positive(v, "parallel", 4, 32)?,
                    review_on_risk: !flag(v, "no_auto_hold")?,
                };
                self.areas.insert(k.clone(), a);
                Ok(json!({"id":k}))
            }
            "assign" | "unassign" => {
                let who = field(v, "session")?;
                let scope = field(v, "scope")?;
                self.sid(who)?;
                self.right(actor, scope, "assign")?;
                if op == "unassign" {
                    self.detach(scope, who)?;
                } else {
                    let brief = bounded(field(v, "brief")?)?;
                    let required = if v.get("required").is_some() {
                        ensure!(own, "only the owner pins inputs");
                        let ids = words(v, "required")?;
                        ensure!(
                            ids.len() <= 32 && ids.iter().all(|id| self.items.contains_key(id)),
                            "invalid required input"
                        );
                        ids.into_iter().collect()
                    } else {
                        self.area(scope)?
                            .duties
                            .get(who)
                            .map(|d| d.required.clone())
                            .unwrap_or_default()
                    };
                    let a = self.areas.get_mut(scope).unwrap();
                    let epoch = a.duties.get(who).map_or(1, |d| d.epoch + 1);
                    a.duties.insert(
                        who.into(),
                        Duty {
                            required,
                            brief,
                            epoch,
                            active: true,
                        },
                    );
                }
                Ok(json!({"id":who,"scope":scope}))
            }
            "grant" | "delegate" => {
                let key = id(v, "id")?;
                let who = field(v, "session")?;
                let scope = field(v, "scope")?;
                self.duty(who, scope)?;
                let rights: Set<_> = words(v, "rights")?.into_iter().collect();
                ensure!(
                    !rights.is_empty() && rights.is_subset(&self.area(scope)?.ceiling),
                    "grant exceeds ceiling"
                );
                ensure!(!self.grants.contains_key(&key), "duplicate grant");
                let parent = if own {
                    None
                } else {
                    let parent = id(v, "parent")?;
                    let g = self.grants.get(&parent).context("parent missing")?;
                    ensure!(
                        self.grant_ok(&parent)
                            && g.target == actor
                            && g.scope == scope
                            && g.rights.contains("delegate")
                            && rights.is_subset(&g.rights),
                        "cannot delegate"
                    );
                    Some(parent)
                };
                self.grants.insert(
                    key.clone(),
                    Grant {
                        issuer: actor.into(),
                        target: who.into(),
                        scope: scope.into(),
                        rights,
                        parent,
                        valid: true,
                    },
                );
                Ok(json!({"id":key}))
            }
            "revoke" => {
                let key = field(v, "id")?;
                let g = self.grants.get(key).context("unknown grant")?;
                ensure!(
                    own || g.issuer == actor || g.target == actor,
                    "not grant owner"
                );
                ensure!(
                    own || v.get("scope").is_none() || v["scope"] == g.scope,
                    "grant outside scope"
                );
                self.grants.get_mut(key).unwrap().valid = false;
                // Lost access cannot silently reappear when a new grant is later issued.
                let expired: Vec<_> = self
                    .links
                    .keys()
                    .filter(|id| !self.link_ok(id))
                    .cloned()
                    .collect();
                for id in expired {
                    self.links.get_mut(&id).unwrap().enabled = false;
                }
                Ok(json!({"id":key}))
            }
            "connect" | "subscribe" | "share_context" => {
                let k = id(v, "id")?;
                let scope = id(v, "scope")?;
                let dest = if v.get("dest").is_some() {
                    id(v, "dest")?
                } else {
                    scope.clone()
                };
                let src = id(v, "from")?;
                let dst = id(v, "to")?;
                ensure!(src != dst || scope != dest, "self-loop");
                self.sid(&src)?;
                self.duty(&dst, &dest)?;
                if !own || op != "share_context" {
                    self.duty(&src, &scope)?;
                }
                ensure!(own || scope == dest, "cross-scope share requires owner");
                ensure!(
                    self.allowed(&dst, &dest, "read"),
                    "recipient lacks read permission"
                );
                let authority = if own {
                    None
                } else {
                    Some(self.right(actor, &scope, "connect")?)
                };
                let kinds: Set<_> = words(v, "kinds")?.into_iter().collect();
                let pick: Set<_> = words(v, "items")?.into_iter().collect();
                ensure!(
                    !self.links.contains_key(&k)
                        && kinds.iter().all(|k| TYPES.contains(&k.as_str())),
                    "invalid relation"
                );
                if op == "share_context" {
                    ensure!(
                        !pick.is_empty() && kinds.is_empty(),
                        "select specific items"
                    )
                } else {
                    ensure!(pick.is_empty() && !kinds.is_empty(), "select event kinds")
                }
                for i in &pick {
                    let n = self.items.get(i).context("unknown item")?;
                    ensure!(
                        n.author == src && n.scope == scope && self.valid_item(i),
                        "not available"
                    );
                    if !own {
                        ensure!(
                            self.visible(actor, &scope, i).is_some(),
                            "cannot pass unseen evidence"
                        )
                    }
                }
                let since = if !pick.is_empty() || flag(v, "history")? {
                    0
                } else {
                    self.seq
                };
                let mode =
                    v["mode"]
                        .as_str()
                        .unwrap_or(if op == "subscribe" { "now" } else { "next" });
                ensure!(["now", "next", "pull"].contains(&mode), "delivery mode");
                let wake = flag(v, "wake")?;
                if wake && !own {
                    self.right(actor, &scope, "activate")?;
                }
                let cap = positive(v, "bytes", 4096, 131072)? as usize;
                ensure!(
                    own || v.get("priority").is_none(),
                    "only owner may rank external evidence"
                );
                let priority = positive(v, "priority", 1, 5)? as u8;
                self.links.insert(
                    k.clone(),
                    Link {
                        priority,
                        src,
                        dst,
                        scope,
                        dest,
                        since,
                        kinds,
                        pick,
                        mode: mode.into(),
                        wake,
                        enabled: true,
                        issuer: actor.into(),
                        authority,
                        cap,
                    },
                );
                let mut delivered = 0;
                if since == 0 {
                    let items = self.items.keys().cloned().collect::<Vec<_>>();
                    for i in items {
                        if self.deliver(&k, &i) {
                            delivered += 1
                        }
                    }
                }
                Ok(json!({"id":k,"delivered":delivered}))
            }
            "disconnect" => {
                let k = field(v, "id")?;
                let r = self.links.get_mut(k).context("missing relation")?;
                ensure!(
                    own || r.issuer == actor || r.dst == actor || r.src == actor,
                    "cannot disconnect"
                );
                ensure!(
                    own || v.get("scope").is_none()
                        || v["scope"] == r.scope && v["scope"] == r.dest,
                    "relation outside scope"
                );
                r.enabled = false;
                Ok(json!({"id":k}))
            }
            "handoff" | "redirect" | "restrict" => {
                let scope = field(v, "scope")?;
                self.can_manage(actor, scope)?;
                if let Some(basis) = v.get("revision") {
                    ensure!(basis.as_u64() == Some(self.area(scope)?.rev), "stale basis")
                }
                if let Some(basis) = v.get("basis") {
                    let k = basis.as_str().context("basis")?;
                    ensure!(
                        self.valid_item(k) && self.items[k].scope == scope,
                        "inactive basis"
                    );
                }
                if op == "handoff" {
                    let src = field(v, "from")?;
                    let dst = field(v, "to")?;
                    self.duty(dst, scope)?;
                    ensure!(
                        src != dst && self.allowed(dst, scope, "decide"),
                        "target needs independent decision grant"
                    );
                    ensure!(
                        self.area(scope)?.lead.as_deref().is_none_or(|s| s == src),
                        "wrong previous lead"
                    );
                    if !own {
                        self.right(actor, scope, "assign")?;
                    }
                    self.detach(scope, src)?;
                    ensure!(
                        self.allowed(dst, scope, "decide"),
                        "successor grant depends on former lead"
                    );
                    self.areas.get_mut(scope).unwrap().lead = Some(dst.into());
                    if v.get("items").is_some() {
                        ensure!(
                            own,
                            "shared items require explicit owner transfer or separate relation"
                        );
                        self.control(USER,"share_context",&json!({"scope":scope,"from":src,"to":dst,"id":format!("handoff-{}",self.seq),"items":v["items"],"mode":"next"}))?;
                    }
                }
                let a = self.areas.get_mut(scope).unwrap();
                if op == "restrict" {
                    let gate = field(v, "gate")?;
                    ensure!(["open", "evidence", "hold"].contains(&gate), "unknown gate");
                    a.gate = gate.into();
                } else {
                    a.gate = "open".into();
                    if op == "redirect" {
                        a.directive = bounded(field(v, "constraints")?)?;
                    }
                }
                a.rev += 1;
                self.proof.remove(scope);
                Ok(json!({"id":scope,"revision":a.rev,"gate":a.gate}))
            }
            _ => bail!("unrecognized authority command"),
        }
    }
}
