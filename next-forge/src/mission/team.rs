//! Per-mission staffing. The transport duty "builder" always stays read-only.
//! Authority comes from the committed roster, never the prompt or proposed role.
use super::*;
use std::collections::BTreeMap;
mod budget;
mod lock;
mod outlook;
mod policy;
mod queue;
pub(super) mod tools;
mod transition;
pub(super) use lock::failed_gate;
pub(super) use queue::{Queue, check_claim, claim, dispatch, marked};
pub(super) use transition::{ack, advance, change, ready, request, review};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Member {
    pub(super) seat: String,
    pub(super) work: String,
    pub(super) role: String,
    pub(super) first: Value,
    pub(super) read: bool,
    pub(super) compared: bool,
    pub(super) receipt: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Team {
    #[serde(default)]
    pub(super) v2: bool,
    #[serde(default)]
    locked: BTreeMap<String, u64>,
    #[serde(default)]
    schedule: budget::Schedule,
    pub(super) goal: String,
    pub(super) original: String,
    pub(super) reason: String,
    pub(super) version: u64,
    pub(super) read_version: u64,
    pub(super) members: Vec<Member>,
    pub(super) stage: String,
    pub(super) audit: Value,
    pub(super) correction: String,
    pub(super) proposal: Vec<String>,
    initial: usize,
    max: usize,
    three: i64,
    turns: usize,
    window: usize,
    used: Vec<i64>,
    pub(super) reviews: usize,
    claims: BTreeMap<String, (String, u64, u64, u64)>,
    pub(super) pending: Vec<usize>,
    #[serde(default)]
    grant_epoch: u64,
    #[serde(default)]
    must_accept: bool,
    #[serde(default)]
    ack_turn: u64,
    #[serde(default)]
    alert: bool,
    #[serde(default)]
    pub(super) obligation: Value,
    #[serde(default)]
    last_gate: Value,
    #[serde(default)]
    observation: Value,
    #[serde(default)]
    tier: u64,
    #[serde(default)]
    recheck: bool,
    // The vacant seat is not an interim shrink when replacing a member.
    #[serde(default)]
    replacing_from: Option<usize>,
    // A may continue alone after sealing. Multi-person control previously
    // held elsewhere requires a new explicit transfer and an acceptance.
    #[serde(default)]
    former_controller: Option<String>,
    baseline: i64,
    carried: i64,
    notified: i64,
    last: String,
    retry_stage: String,
    conflict: bool,
    auto: bool,
    audit_rev: u64,
    integrated: u64,
}

impl Team {
    pub(super) fn waiting_for_window(&self, at: i64) -> bool {
        self.used.len() < self.turns && self.recent(at) >= self.window
    }
    pub(super) fn fence(&mut self, epoch: u64) {
        if self.stage == "handoff" && self.grant_epoch != epoch {
            self.retry_stage = "handoff".into();
            self.set("blocked", "授权轮次已变化，须重新确认交接权限");
        }
    }
    fn add(&mut self, work: String, role: &str) {
        let seat = ((b'A' + self.members.len() as u8) as char).to_string();
        self.members.push(Member {
            seat,
            work,
            role: role.into(),
            ..Member::default()
        });
    }
    fn roles(&self) -> Vec<String> {
        self.members
            .iter()
            .filter(|i| i.role != "auditor")
            .map(|i| i.role.clone())
            .collect()
    }
    fn incoming(&self) -> bool {
        self.members.last().is_some_and(|i| i.role == "auditor")
    }
    fn ids(&self) -> Vec<String> {
        self.members
            .iter()
            .filter(|p| !matches!(p.role.as_str(), "retired" | "auditor"))
            .map(|p| p.work.clone())
            .collect()
    }
    fn elapsed(&self, c: &Connection, m: &Mission, ids: &[String], at: i64) -> Result<i64> {
        if self.v2 {
            return Ok(policy::effective(c, m, ids, at)?.0);
        }
        policy::clock(c, m, ids, at)
    }
    fn active_ms(&self, c: &Connection, m: &Mission, at: i64) -> Result<i64> {
        Ok(self.tier_ms(self.elapsed(c, m, &self.ids(), at)?))
    }
    fn tier_ms(&self, elapsed: i64) -> i64 {
        (elapsed - self.baseline)
            .max(0)
            .saturating_add(self.carried)
    }
    fn threshold(&self) -> i64 {
        policy::threshold(
            self.replacing_from
                .unwrap_or_else(|| policy::count(&self.roles())),
            self.three,
        )
    }
    fn recent(&self, at: i64) -> usize {
        self.used
            .iter()
            .filter(|ts| **ts > at.saturating_sub(600_000))
            .count()
    }
    fn reserve(&self, m: &Mission) -> usize {
        if self.v2 {
            return self.minimum(m);
        }
        if m.review {
            2usize.saturating_sub(self.reviews)
        } else {
            0
        }
    }
    pub(super) fn room(&self, m: &Mission, extra: usize) -> bool {
        self.used.len() + extra + self.reserve(m) <= self.turns
    }
    fn can_invite(&self, m: &Mission, w: &Work) -> bool {
        self.invite_reason(m, w).is_empty()
    }
    fn set(&mut self, stage: &str, why: &str) {
        if self.v2
            && self.obligation.is_object()
            && self.obligation["stage"] != "resolved"
            && !(matches!(stage, "working" | "blocked" | "handoff")
                && self.obligation["stage"] == "pending")
        {
            self.obligation["stage"] = json!(stage);
            self.obligation["reason"] = json!(why);
        }
        self.stage = stage.into();
        self.version += 1;
        self.last = why.into();
    }
    pub(super) fn blocked(&self) -> bool {
        self.stage != "working" || !self.pending.is_empty()
    }
}
pub(super) fn configure(
    m: &Mission,
    q: &Value,
    prompt: &str,
    version: &driver::goal::Version,
) -> Result<Team> {
    let limit = |k: &str, d: usize, h: usize| -> Result<usize> {
        Ok(q.get(k)
            .map_or(Some(d as u64), Value::as_u64)
            .filter(|n| *n >= 1 && *n <= h as u64)
            .with_context(|| format!("{k} 需要 1 至 {h} 的整数"))? as usize)
    };
    let initial = limit("startRoles", 1, 6)?;
    let max = limit("maxRoles", 6, 6)?;
    let three = limit("threeMinutes", 45, 60)? as i64;
    ensure!(
        initial <= max && matches!(three, 45 | 60),
        "起步人数不可超过上限，三人档可选45或60分钟"
    );
    ensure!(
        !m.allow_consult && q.get("fourthRole").is_none(),
        "team 不能另开协查或提前指定新人岗位"
    );
    ensure!(initial == 1 || m.review, "多人委托必须保留独立终审");
    ensure!(
        m.review || m.verification.is_null(),
        "机器复验委托须保留独立终审"
    );
    let turns = limit("teamTurns", 48, 4096)?;
    let window = limit("windowTurns", 12, 4096)?;
    team_opening(initial, m.review, m.limit as usize, turns, m.peer)?;
    let original = if q.get("originalRequest").is_some() {
        required(q, "originalRequest", 65536)?
    } else {
        prompt.into()
    };
    let reason = if q.get("userReason").is_some() {
        required(q, "userReason", 8192)?
    } else {
        String::new()
    };
    Ok(Team {
        v2: true,
        locked: BTreeMap::new(),
        schedule: budget::Schedule::read(q, m, initial, window)?,
        goal: version.digest.clone(),
        original,
        reason,
        version: 1,
        read_version: 0,
        members: Vec::new(),
        stage: "working".into(),
        audit: Value::Null,
        correction: String::new(),
        proposal: Vec::new(),
        initial,
        max,
        three,
        turns,
        window,
        used: Vec::new(),
        reviews: 0,
        claims: BTreeMap::new(),
        pending: Vec::new(),
        grant_epoch: 0,
        must_accept: false,
        ack_turn: 0,
        alert: false,
        obligation: Value::Null,
        last_gate: Value::Null,
        observation: Value::Null,
        tier: 1,
        recheck: false,
        replacing_from: None,
        former_controller: None,
        baseline: 0,
        carried: 0,
        notified: 0,
        last: format!("按 {initial} 人开工"),
        retry_stage: String::new(),
        conflict: false,
        auto: false,
        audit_rev: 0,
        integrated: 0,
    })
}
pub(super) fn lead_profile(m: &Mission) -> String {
    format!(
        "[NEXT-FORGE:team:lead]\n{}\n你是 A，负责唯一工作副本及集成。按 forge_mission_context 的最新 team 执行，已移交的调度权不得继续使用。读取并核对成员材料后整合，验收要求保持原样。平台独立执行时间锁和人员调度。你无权增员、延期或否决检查，forge_team_request 仅记录事实线索。收到审计通知先保留现场，暂停相关写入，说明真实进度、未完内容和已有风险，结束本轮等待接续。纠偏轮仅处理已指出的问题，不得自行解除复核。",
        agent::instructions(m)
    )
}
pub(super) fn begin(c: &Connection, m: &mut Mission, q: &Value) -> Result<()> {
    let team = m.team.as_ref().unwrap();
    let mut roles = policy::initial(team.initial);
    if let Some(duties) = q.get("initialDuties") {
        let custom: Vec<String> =
            serde_json::from_value(duties.clone()).context("开工岗位须按席位填写")?;
        ensure!(
            policy::count(&custom) == team.initial && custom.len() == team.initial,
            "开工岗位数须与起步人数一致，不能预留退场席位"
        );
        policy::validate(&roles, &custom, false, team.max, true)?;
        roles = custom;
    }
    let lead = store::load(c, &m.lead)?;
    participants::assign(c, m, &lead)?;
    for (i, role) in roles.iter().enumerate() {
        let work = if i == 0 {
            lead.id.clone()
        } else {
            agent::child(
                c,
                m,
                &lead,
                "builder",
                "你是开工成员。先读 forge_mission_context，核对所在分支和当前分工，按角色提交一份可核实的工作回执。",
            )?
        };
        let t = m.team.as_mut().unwrap();
        t.add(work, role);
        if i > 0 {
            t.pending.push(i);
        }
    }
    log(c, m, "team.start", json!({"roles":roles}))
}

// Public progress is derived from existing receipts. Never copy the first
// assessment, the blind material or its contents onto the staffing board.
fn audit_display(t: &Team, p: &Member, job: &Work, lead: &Work) -> (&'static str, &'static str) {
    let revised = p.first["leadRev"].as_u64().is_some_and(|r| r < t.audit_rev);
    let follow = p.first["rev"].as_u64().is_some_and(|r| r < job.rev);
    if matches!(job.status.as_str(), "queued" | "starting") {
        return if revised {
            ("待启动纠偏复查", "等待原审计者复查 A 的修正成果")
        } else if follow {
            ("待启动复查", "等待原审计者继续对照，保留原初判")
        } else {
            ("待启动审计", "排队等待独立初判，尚未接岗")
        };
    }
    if t.audit.is_object() {
        return if !flow::terminal(job) {
            ("已交结论，待收尾", "已提交审计结论，等待本轮结束")
        } else if job.status != "done" {
            ("回执待核", "审计回合未正常结束，等待平台核验")
        } else if (t.auto || lead.mode == "copy") && !flow::terminal(lead) {
            (
                "已交结论，等 A 收工",
                "等待 A 结束本轮，按最终提交的版本核对审计结论",
            )
        } else {
            ("已交结论，待核验", "等待平台核对版本与本轮回执，暂不授岗")
        };
    }
    if flow::terminal(job) || job.status == "stopping" {
        return ("未交结论", "未取得本轮审计结论，等待平台核验");
    }
    if revised {
        return ("纠偏复查中", "由原审计者复查修正成果、原反例和正常对照");
    }
    if follow && t.recheck {
        return ("差异复查中", "由原审计者核对入场快照与最新提交的差异");
    }
    if follow {
        return ("补证复查中", "由原审计者重读证据并继续对照，保留原初判");
    }
    if p.first.is_null() {
        ("独立初判中", "只读核查原始要求和一手事实，先提交独立初判")
    } else if !p.compared {
        ("已交初判，待对照", "初判已提交，等待读取对照材料")
    } else {
        ("对照审计中", "已读取对照材料，等待提交路线审计结论")
    }
}

pub(super) fn status(c: &Connection, m: &Mission, w: &Work) -> Result<Value> {
    let t = m.team.as_ref().context("当前不是 team 委托")?;
    let at = now();
    let mut timing = if t.v2 {
        policy::timing(c, m, &t.ids(), at)?
    } else {
        Value::Null
    };
    let time = if t.v2 {
        t.tier_ms(timing["activeMs"].as_i64().context("缺少有效工时")?)
    } else {
        t.active_ms(c, m, at)?
    };
    if t.v2 {
        timing["baselineMs"] = json!(t.baseline);
        timing["carriedMs"] = json!(t.carried);
        timing["tierMs"] = json!(time);
        timing["tier"] = json!(t.tier);
        timing["remainingMs"] = json!((t.notified + t.threshold() - time).max(0));
        if m.phase == "working"
            && t.stage == "working"
            && t.obligation["stage"] != "pending"
            && w.status == "running"
        {
            timing["outlook"] = outlook::estimate(&timing, t.deadline());
        }
    }
    let budget = t.live_budget(c, m, at)?;
    let threshold = t.threshold();
    let total = t.roles();
    let finished = matches!(m.phase.as_str(), "cancelled" | "delivered");
    let reviewing = m.phase == "reviewing";
    let count = if finished {
        0
    } else {
        policy::count(&total) + usize::from(reviewing)
    };
    let all = count + usize::from(!finished && t.incoming());
    let due =
        m.phase == "working" && t.stage == "working" && (t.alert || time >= t.notified + threshold);
    let chief = if finished || t.v2 && (reviewing || t.former_controller.is_some()) {
        ""
    } else {
        t.members[policy::leader(&total)].seat.as_str()
    };
    let mut members = Vec::new();
    let mut seats = Vec::new();
    let mut audit_label = None;
    let mut audit_next = None;
    let mut obligation = t.obligation.clone();
    let proposal = t
        .members
        .iter()
        .zip(&t.proposal)
        .map(|(p, r)| format!("{} {}", p.seat, policy::label(r)))
        .collect::<Vec<_>>()
        .join(" · ");
    for p in &t.members {
        let role = if finished { "retired" } else { p.role.as_str() };
        let job = store::load(c, &p.work)?;
        if role == "auditor"
            && t.stage == "audit"
            && obligation.is_object()
            && matches!(job.status.as_str(), "queued" | "starting")
        {
            obligation["stage"] = json!("queued");
        }
        if role != "retired" {
            let label = if role == "auditor" && t.v2 {
                let label = match t.stage.as_str() {
                    "audit" => {
                        let (label, action) = audit_display(t, p, &job, w);
                        audit_next = Some(format!(
                            "{} · {action} · 核对 A 第 {} 轮",
                            p.seat, t.audit_rev
                        ));
                        label
                    }
                    "handoff" if t.proposal.last().is_some_and(|role| role == "retired") => {
                        "审毕待退出"
                    }
                    "handoff" if matches!(job.status.as_str(), "queued" | "starting") => {
                        "待启动试岗"
                    }
                    "handoff" if p.receipt.is_object() => "试岗已交回执",
                    "handoff" if flow::terminal(&job) => "试岗未交回执",
                    "handoff" => "试岗中",
                    "correcting" => "等 A 纠偏后复查",
                    "correction" => "纠偏待核",
                    "decision" => "审毕待定岗",
                    "escalated" => "等待外部裁定",
                    "blocked" => "入场受阻",
                    _ => policy::label(role),
                };
                audit_label = Some(label);
                label
            } else if role == "auditor" && t.stage == "handoff" {
                "试岗"
            } else if role == "auditor" && matches!(job.status.as_str(), "queued" | "starting") {
                "待启动审计"
            } else if role == "auditor" && matches!(t.stage.as_str(), "correcting" | "correction") {
                "纠偏复核"
            } else {
                policy::label(role)
            };
            seats.push(format!("{} {}", p.seat, label));
        }
        members.push(json!({"seat":p.seat,"work":p.work,"role":role,"status":job.status,"rev":job.rev,"reported":!p.receipt.is_null()}));
    }
    if reviewing {
        let r = store::load(c, &m.reviewer)?;
        seats.push("独立终审".into());
        members.push(json!({"seat":"R","work":m.reviewer,"role":"review","status":r.status}));
    }
    let stage = if m.phase != "working" {
        m.phase.as_str()
    } else {
        t.stage.as_str()
    };
    let handoff = t.stage == "handoff";
    let addition = if all == count {
        String::new()
    } else {
        format!(
            " + {} {}",
            t.members.last().unwrap().seat,
            if let Some(label) = audit_label {
                label
            } else if handoff {
                "试岗"
            } else if t.stage == "correcting" {
                "等待纠偏复查"
            } else if t.stage == "correction" {
                "纠偏待核"
            } else if t.stage == "decision" {
                "审毕待定岗"
            } else if t.stage == "escalated" {
                "等待外部裁定"
            } else if t.stage == "blocked" {
                "入场受阻"
            } else if members
                .last()
                .is_some_and(|p| matches!(text(p, "status"), "queued" | "starting"))
            {
                "待启动审计"
            } else if !t.correction.is_empty() {
                "复查"
            } else {
                "审计"
            }
        )
    };
    let headline = format!(
        "{} 人在岗{} · 本档 {} 分 {} 秒 / {} 分钟 · 常规 {} / {} · 终审已派 {}，预留 {}",
        count,
        addition,
        time / 60000,
        time / 1000 % 60,
        threshold / 60000,
        t.members.len(),
        budget["regularLimit"],
        t.reviews,
        budget["reviewReserve"]
    );
    let can = t.can_invite(m, w);
    let recent = t.recent(at);
    let next = match stage {
        "audit" if audit_next.is_some() => {
            let mut action = audit_next.unwrap_or_default();
            if recent >= t.window && obligation["stage"] == "queued" {
                action.push_str(" · 等待十分钟滚动窗口释放");
            }
            action
        }
        "audit" if recent >= t.window && obligation["stage"] == "queued" => {
            "审计已排队，等待十分钟滚动窗口释放".into()
        }
        "audit" => "只读初判，再核对旧记录和审计路线，暂不授岗".into(),
        "internal" => "已达资源边界，由在队独立检查者复核（有历史上下文）".into(),
        "escalated" => t.last.clone(),
        "handoff" if t.must_accept => "等待 A 核对交接并确认接任".into(),
        "handoff" => "等待本职回执，原主控继续负责".into(),
        "correction" => format!("尚未放行，须补证后重审。{}", text(&t.audit, "action")),
        "correcting" => "A 仅纠正已确认的问题，交卷后由原审计者重查".into(),
        "decision" if t.former_controller.is_some() && policy::count(&t.proposal) > 1 => {
            "审计通过。上任主控已卸任，多人分工须重新授权并确认接任".into()
        }
        "decision" => "审计通过，等待确认拟任分工".into(),
        "blocked" => t.last.clone(),
        "working" if t.used.len() >= t.turns => "已达本单回合上限".into(),
        "working" if recent >= t.window => "10 分钟回合额度暂满，等待空位".into(),
        "working" if !t.pending.is_empty() => "等待原班履职回执".into(),
        "working" if due && t.v2 => "已到时间锁，平台独立调度审计".into(),
        "working" if due => {
            if can {
                "已到复看点，检查超支原因和可并行余量".into()
            } else {
                "已到复看点，仅可调整原班或缩编".into()
            }
        }
        "working" if t.v2 => format!(
            "本档再用 {} 秒由平台独立检查。{}",
            (t.notified + threshold - time + 999).max(0) / 1000,
            if can {
                "已授权自动入场".into()
            } else {
                t.invite_reason(m, w)
            }
        ),
        "working" => format!(
            "本档再用 {} 秒复看，{}",
            (t.notified + threshold - time + 999) / 1000,
            if can {
                "有证据可提前申请审计"
            } else {
                "暂不增员"
            }
        ),
        "reviewing" => "封存后独立验收".into(),
        _ => m.reason.clone(),
    };
    Ok(
        json!({"headline":headline,"seats":seats.join(" · "),"next":next,"stage":stage,"version":t.version,
        "policyVersion":if t.v2 {2}else{1},"budget":budget,"obligation":obligation,"timing":timing,
        "nextThresholdMs": t.notified+threshold,"observation":t.observation,
        "replacementFrom":t.replacing_from,"previousController":t.former_controller,
        "formalRoles":count,"roles":all,"initialRoles":t.initial,"maxRoles":t.max,"controller":chief,
        "started":t.members.len(),"reviews":t.reviews,"threeMinutes":t.three,"tierMs":time,"thresholdMs":threshold,
        "teamTurns":t.turns,"windowTurns":t.window,"usedTurns":t.used.len(),"recentTurns":recent,
        "members":members,"audit":t.audit,"auditLabel":audit_label,"reason":t.last,"canInvite":can,"due":due,"proposal":t.proposal,"proposalSeats":proposal,
        "correction":t.correction,"authorityRequired":t.conflict||t.retry_stage=="handoff"||
            (t.former_controller.is_some() && t.stage=="decision" && policy::count(&t.proposal)>1),"review":m.review,
        "mustAccept":t.must_accept && t.stage=="handoff" && t.pending.is_empty()}),
    )
}
