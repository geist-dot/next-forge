//! Only the role assigned on promotion is gated. A retry gets a new work,
//! a new thread and a new first read. Prior attempts remain in mission_log.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Entry {
    pub(super) role: String,
    work: String,
    lead_rev: u64,
    identity: Value,
    claim: Option<(u64, String)>,
    pub(super) initial: Value,
    pub(super) compared: bool,
    previous: Value,
    facts: Value,
    pub(super) audit: Value,
    remedy: Value,
}

impl Entry {
    pub(super) fn new(role: &str, previous: Value) -> Self {
        Self {
            role: role.into(),
            work: String::new(),
            lead_rev: 0,
            identity: Value::Null,
            claim: None,
            initial: Value::Null,
            compared: false,
            previous,
            facts: Value::Null,
            audit: Value::Null,
            remedy: Value::Null,
        }
    }
    fn matches(&self, w: &Work, epoch: u64) -> bool {
        self.work == w.id && self.role == w.duty && self.identity == identity(w, epoch)
    }
}
fn identity(w: &Work, epoch: u64) -> Value {
    json!({"work":w.id,"role":w.duty,"rev":w.rev,"thread":w.thread,
        "instance":w.instance,"turn":w.turn,"epoch":epoch})
}

pub(in crate::mission::supervision) fn bind(s: &mut State, duty: &str, key: &str, lead_rev: u64) {
    if let Some(e) = s
        .adaptive
        .as_mut()
        .and_then(|p| p.entry.as_mut())
        .filter(|e| e.role == duty)
    {
        if key != e.work {
            e.initial = Value::Null;
            e.facts = Value::Null;
        }
        e.audit = Value::Null;
        e.claim = None;
        e.work = key.into();
        e.lead_rev = lead_rev;
        e.identity = Value::Null;
        e.compared = false;
    }
}

fn current<'a>(s: &'a mut State, w: &Work, lead: &Work) -> Result<Option<&'a mut Entry>> {
    let Some(e) = s.adaptive.as_mut().and_then(|p| p.entry.as_mut()) else {
        return Ok(None);
    };
    ensure!(
        s.rev == lead.rev
            && e.lead_rev == lead.rev
            && w.id == e.work
            && w.duty == e.role
            && w.parent == lead.id
            && (w.rev == 1
                || (e.initial["identity"]["work"] == w.id
                    && e.initial["identity"]["thread"] == w.thread))
            && !w.thread.is_empty()
            && !w.instance.is_empty()
            && !w.turn.is_empty()
            && s.receipt.is_null(),
        "入场对话、施工轮次或回执已变更"
    );
    Ok(Some(e))
}

// Return true only for the allowlisted blind view. Neither inspector input
// merging nor verification feedback is consumed by a blind read.
pub(in crate::mission) fn entry_context(
    c: &Connection,
    m: &mut Mission,
    w: &Work,
    lead: &Work,
    v: &mut Value,
) -> Result<bool> {
    let Some(s) = m.supervision.as_ref().filter(|s| s.joining(&w.duty)) else {
        return Ok(false);
    };
    v["brief"] = s.brief(m);
    let facts = if s
        .adaptive
        .as_ref()
        .and_then(|p| p.entry.as_ref())
        .is_some_and(|e| e.facts.is_null())
    {
        let mut facts = clockwork::audit_facts(c, m, lead)?;
        facts["leadRev"] = json!(lead.rev);
        facts["status"] = json!(lead.status);
        facts["candidate"] = m.repair_feedback["seq"].clone();
        Some(facts)
    } else {
        None
    };
    let e = current(m.supervision.as_mut().unwrap(), w, lead)?.context("缺少入场检查")?;
    ensure!(
        e.claim
            .as_ref()
            .is_some_and(|(epoch, instance)| *epoch == m.epoch && *instance == w.instance),
        "本轮领取已过期，请重试"
    );
    if e.identity.is_null() {
        e.identity = identity(w, m.epoch)
    }
    ensure!(e.matches(w, m.epoch), "入场身份已过期，请重试");
    if e.initial.is_null() {
        if let Some(facts) = facts {
            e.facts = facts;
        }
        v["entryCheck"] = json!({"phase":"initial","currentRole":"auditor","role":w.duty,"facts":e.facts,
            "instruction":"先独立核查，用 forge_first_check 提交依据及待核对点，再读取交接。"});
        return Ok(true);
    }
    v["entryCheck"] = json!({"phase":"compare","currentRole":"auditor","role":w.duty,"initial":e.initial,
        "previous":e.previous,"remedy":e.remedy,"audit":e.audit,"instruction":"核对旧方案和证据，提交 forge_route_audit。只有 clear 可以履行预定职责，其余情况提出纠偏建议并结束本轮。"});
    if !e.compared {
        e.compared = true;
        let stamp = e.identity.clone();
        if matches!(w.duty.as_str(), "controller" | "builder") {
            let s = m.supervision.as_mut().unwrap();
            s.observations = s.observation(lead);
        }
        log(
            c,
            m,
            "adaptive.compared",
            json!({"identity":stamp,"leadRev":lead.rev}),
        )?;
    }
    Ok(false)
}

pub(in crate::mission) fn first_check(
    c: &Connection,
    m: &mut Mission,
    w: &Work,
    lead: &Work,
    args: &Value,
) -> Result<Value> {
    let s = m.supervision.as_mut().context("未启用入场检查")?;
    let e = current(s, w, lead)?.context("本轮无需入场初判")?;
    ensure!(
        e.initial.is_null() && e.matches(w, m.epoch),
        "须在当前实例先读事实，且只能提交一次初判"
    );
    let status = required(args, "status", 16)?;
    ensure!(matches!(status.as_str(), "clear" | "risk"), "无效的初判");
    let record = json!({"status":status,"evidence":required(args,"evidence",4096)?,
        "check":required(args,"check",4096)?,"identity":e.identity,"leadRev":lead.rev,"at":now()});
    e.initial = record.clone();
    log(c, m, "adaptive.initial", record)?;
    Ok(json!({"recorded":true,"next":"forge_mission_context"}))
}

pub(in crate::mission::supervision) fn valid_entry(s: &State, w: &Work, epoch: u64) -> bool {
    s.adaptive
        .as_ref()
        .and_then(|p| p.entry.as_ref())
        .is_none_or(|e| {
            e.lead_rev == s.rev
                && e.matches(w, epoch)
                && !e.initial.is_null()
                && e.compared
                && e.audit["outcome"] == "clear"
        })
}

pub(in crate::mission::supervision) fn require_compared(
    s: &State,
    w: &Work,
    epoch: u64,
) -> Result<()> {
    if w.duty != "lead" {
        ensure!(
            valid_entry(s, w, epoch),
            "先读原始材料、提交 forge_first_check，再读交接并通过 forge_route_audit 才能正式履职"
        );
    }
    Ok(())
}
pub(in crate::mission::supervision) fn accept(
    c: &Connection,
    m: &mut Mission,
    lead: &Work,
) -> Result<bool> {
    let start = if m.supervision.as_ref().is_some_and(|s| {
        s.joining("inspector")
            && s.structure == "small"
            && s.adaptive
                .as_ref()
                .is_some_and(|p| p.initial == 2 && p.three_start == 0)
    }) {
        Some(clockwork::read(c, m, lead, now())?.active_ms)
    } else {
        None
    };
    let s = m.supervision.as_mut().unwrap();
    let Some(e) = s.adaptive.as_mut().and_then(|p| p.entry.take()) else {
        return Ok(false);
    };
    let p = s.adaptive.as_mut().unwrap();
    if let Some(ms) = start {
        p.three_start = ms;
    }
    p.last_audit = e.audit.clone();
    let record = json!({"identity":e.identity,"role":e.role,"leadRev":e.lead_rev,"audit":e.audit,"threeStartMs":start,
        "controller":s.controller,"receipt":s.receipt});
    log(c, m, "adaptive.joined", record)?;
    Ok(true)
}

// A pause or revocation between claim, dispatch and the very first read
// must fence the old instance even if it has never called a tool.
pub(crate) fn claim_entry(c: &Connection, w: &Work) -> Result<()> {
    if w.mission.is_empty()
        || !matches!(w.duty.as_str(), "controller" | "inspector" | "builder")
        || !w.profile.contains("forge_first_check")
    {
        return Ok(());
    }
    let mut m = load(c, &w.mission)?;
    let Some(e) = m
        .supervision
        .as_mut()
        .and_then(|s| s.adaptive.as_mut())
        .and_then(|p| p.entry.as_mut())
        .filter(|e| e.role == w.duty)
    else {
        return Ok(());
    };
    ensure!(
        m.phase == "working" && e.work == w.id && e.claim.is_none() && w.parent == m.lead,
        "入场领取已过期"
    );
    e.claim = Some((m.epoch, w.instance.clone()));
    save(c, &mut m)
}

pub(crate) fn check_dispatch(c: &Connection, claimed: &Work, w: &Work) -> Result<()> {
    if w.mission.is_empty() || !matches!(w.duty.as_str(), "controller" | "inspector" | "builder") {
        return Ok(());
    }
    let m = load(c, &w.mission)?;
    let Some(s) = m.supervision.as_ref().filter(|s| s.dynamic()) else {
        return Ok(());
    };
    ensure!(
        m.phase == "working"
            && !store::paused(c)?
            && w.status == "starting"
            && !w.sent
            && w.instance == claimed.instance
            && w.duty == claimed.duty
            && w.parent == m.lead
            && claimed.mission == m.id
            && s.actor() == w.id,
        "动态席位本轮派发资格已失效"
    );
    if let Some(e) = s.adaptive.as_ref().and_then(|p| p.entry.as_ref()) {
        ensure!(
            e.work == w.id
                && e.role == w.duty
                && e.claim
                    .as_ref()
                    .is_some_and(|(epoch, instance)| *epoch == m.epoch && *instance == w.instance),
            "入场领取后授权发生变化，请重试"
        );
    }
    ensure!(Roster::from_mission(m).active(w), "该席位已不再参与本轮");
    Ok(())
}

pub(in crate::mission) fn route_audit(
    c: &Connection,
    m: &mut Mission,
    w: &Work,
    lead: &Work,
    args: &Value,
) -> Result<Value> {
    let s = m.supervision.as_mut().context("未启用动态入场")?;
    let e = current(s, w, lead)?.context("本回合无需路线审计")?;
    ensure!(
        e.matches(w, m.epoch) && !e.initial.is_null() && e.compared && e.audit.is_null(),
        "须先独立初判并重读交接材料，每轮只交一次审计"
    );
    let outcome = required(args, "outcome", 32)?;
    ensure!(
        matches!(
            outcome.as_str(),
            "clear" | "detour" | "dead_end" | "insufficient"
        ),
        "路线结论无效"
    );
    let audit = json!({"outcome":outcome,"identity":e.identity,"leadRev":lead.rev,"at":now(),
        "evidence":required(args,"evidence",4096)?,"action":required(args,"action",4096)?});
    e.audit = audit.clone();
    log(c, m, "adaptive.audit", audit)?;
    Ok(
        json!({"recorded":true,"mayJoin":outcome=="clear","roleInstructions":if outcome=="clear"{Some(duty_instructions(&w.duty,""))}else{None},"next":if outcome=="clear"{"role"}else{"end_turn"}}),
    )
}
pub(in crate::mission::supervision) fn correction(
    s: &State,
    w: Option<&Work>,
    epoch: u64,
) -> Option<String> {
    let e = s.adaptive.as_ref()?.entry.as_ref()?;
    let w = w?;
    if w.status != "done"
        || !e.matches(w, epoch)
        || e.lead_rev != s.rev
        || e.audit.is_null()
        || e.audit["outcome"] == "clear"
    {
        return None;
    }
    Some(format!(
        "独立审计未放行。{}。建议 {}。先纠偏，再确认重审。",
        text(&e.audit, "evidence"),
        text(&e.audit, "action")
    ))
}
pub(in crate::mission::supervision) fn retry_note(m: &mut Mission, q: &Value) -> Result<()> {
    let entry = m
        .supervision
        .as_mut()
        .and_then(|s| s.adaptive.as_mut())
        .and_then(|p| p.entry.as_mut());
    let flagged = entry.filter(|e| !e.audit.is_null() && e.audit["outcome"] != "clear");
    if q.get("text").is_some() {
        ensure!(flagged.is_some(), "仅路线纠偏重审可附纠偏依据");
    }
    if let Some(e) = flagged {
        let input = if q.get("text").is_some() {
            Some(required(q, "text", 8192)?)
        } else {
            None
        };
        e.remedy =
            json!({"priorAudit":e.audit,"correction":input,"scope":"纠偏材料不得扩大原授权"});
    }
    Ok(())
}
