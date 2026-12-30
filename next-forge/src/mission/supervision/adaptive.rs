//! Adaptive staffing is opt-in. Preserve the original lead and all approval
//! boundaries. Promotion, participant registration and the entry gate share
//! one mission transaction. The seal remains an independent review.
use super::*;
mod entry;
pub(crate) use entry::{check_dispatch, claim_entry};
mod view;
pub(super) use entry::{accept, bind, correction, require_compared, retry_note, valid_entry};
pub(in crate::mission) use entry::{entry_context, first_check, route_audit};
pub(super) use view::{present, staffing};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Policy {
    initial: u8,
    max: u8,
    three_minutes: i64,
    fourth_role: String,
    three_start: i64,
    last_audit: Value,
    trigger: String,
    prior_seq: i64,
    failed: Vec<usize>,
    entry: Option<entry::Entry>,
    #[serde(default)]
    handoff: Value,
}

pub(super) fn configure(q: &Value) -> Result<Option<Policy>> {
    let custom = q.get("threeMinutes").is_some() || q.get("fourthRole").is_some();
    if q["structure"] != "adaptive" {
        ensure!(
            !custom && q.get("startRoles").is_none() && q.get("maxRoles").is_none(),
            "仅动态分工可指定起步人数或上限"
        );
        return Ok(None);
    }
    let count = |k: &str, default: u8| -> Result<u8> {
        let Some(v) = q.get(k) else {
            return Ok(default);
        };
        Ok(v.as_u64()
            .filter(|n| (2..=4).contains(n))
            .context("人数应为整数 2、3 或 4")? as u8)
    };
    let initial = count("startRoles", 2)?;
    let max = count("maxRoles", 4)?;
    ensure!(initial <= max, "起步人数超过授权上限");
    ensure!(
        !custom || (initial < 4 && max == 4),
        "三人时间锁和第四席仅适用于可从三人扩编的委托"
    );
    let three_minutes = q
        .get("threeMinutes")
        .map_or(Some(45), Value::as_i64)
        .filter(|m| matches!(m, 45 | 60))
        .context("三人档可选 45 或 60 分钟")?;
    let fourth_role = q
        .get("fourthRole")
        .map_or(Some("controller"), Value::as_str)
        .filter(|s| matches!(*s, "builder" | "controller"))
        .context("第四席可选 controller 或 builder")?;
    Ok(Some(Policy {
        three_minutes,
        fourth_role: fourth_role.into(),
        three_start: 0,
        last_audit: Value::Null,
        initial,
        max,
        trigger: format!("按指定配置 {initial} 人开工"),
        prior_seq: 0,
        failed: Vec::new(),
        entry: None,
        handoff: Value::Null,
    }))
}
impl Policy {
    pub(super) fn initial_structure(&self) -> &'static str {
        match self.initial {
            2 => "micro",
            3 => "small",
            _ => "full",
        }
    }
}
impl State {
    pub(in crate::mission) fn dynamic(&self) -> bool {
        self.adaptive.is_some()
    }
    pub(in crate::mission) fn started_full(&self) -> bool {
        self.adaptive
            .as_ref()
            .map_or(self.structure == "full", |a| a.initial == 4)
    }
    pub(in crate::mission) fn lead_controls(&self) -> bool {
        self.structure != "full" || self.joining("controller") || !self.builder.is_empty()
    }
    pub(super) fn joining(&self, duty: &str) -> bool {
        self.adaptive
            .as_ref()
            .and_then(|p| p.entry.as_ref())
            .is_some_and(|e| e.role == duty)
    }
    fn count(&self) -> u8 {
        match self.structure.as_str() {
            "micro" => 2,
            "small" => 3,
            _ => 4,
        }
    }
    fn threshold(&self, p: &Policy) -> Option<i64> {
        if self.count() >= p.max {
            return None;
        }
        match self.count() {
            2 => Some(600_000),
            3 => Some(p.three_start.saturating_add(p.three_minutes * 60_000)),
            _ => None,
        }
    }
    pub(in crate::mission) fn adaptive_summary(&self) -> Option<Value> {
        self.adaptive
            .as_ref()
            .map(|p| json!({"initialRoles":p.initial,"maxRoles":p.max,"roles":self.count(),"formalRoles":self.count()-u8::from(p.entry.is_some()),"threeMinutes":p.three_minutes,"fourthRole":p.fourth_role}))
    }
}

pub(super) fn micro(m: &mut Mission, lead: &Work) -> bool {
    let Some(s) = m.supervision.as_mut().filter(|s| s.structure == "micro") else {
        return false;
    };
    s.stage = "working".into();
    s.rev = lead.rev;
    s.repair_pending = false;
    true
}

pub(super) fn due(
    c: &Connection,
    m: &Mission,
    s: &State,
    lead: &Work,
) -> Result<Option<&'static str>> {
    let Some(ms) = s.adaptive.as_ref().and_then(|p| s.threshold(p)) else {
        return Ok(None);
    };
    if s.stage != "working" || s.pending() || lead.status != "running" || !m.question_stop.is_null()
    {
        return Ok(None);
    }
    let clock = clockwork::read(c, m, lead, now())?;
    Ok(
        (clock.can_add && clock.active_ms >= ms).then_some(if ms == 600_000 {
            "累计施工满 10 分钟，仍在施工"
        } else {
            if s.adaptive.as_ref().unwrap().three_minutes == 45 {
                "三人档施工满 45 分钟，仍在施工"
            } else {
                "三人档施工满 60 分钟，仍在施工"
            }
        }),
    )
}

// A candidate number is a global event sequence. Compare adjacent seals of
// this builder, never seq+1 or two turns that reused one review.
pub(super) fn repair(c: &Connection, m: &mut Mission) -> Result<Option<&'static str>> {
    let s = m.supervision.as_mut().unwrap();
    let count = s.count();
    let Some(p) = s.adaptive.as_mut() else {
        return Ok(None);
    };
    let f = &m.repair_feedback;
    let Some(seq) = f["seq"].as_i64().filter(|n| *n > p.prior_seq) else {
        return Ok(None);
    };
    if !s.repair_pending || count >= p.max {
        return Ok(None);
    }
    let failed: Vec<usize> = f["checks"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(i, row)| (row["status"] == "fail").then_some(i))
        .collect();
    let repeat = if count == 3 && failed.iter().any(|i| p.failed.contains(i)) {
        let previous: Option<i64> = c.query_row(
            "SELECT max(seq) FROM events WHERE work=? AND kind='release.staged' AND seq<?",
            params![m.lead, seq],
            |r| r.get(0),
        )?;
        previous == Some(p.prior_seq)
    } else {
        false
    };
    p.prior_seq = seq;
    p.failed = failed;
    // A classified machine failure justifies inspection. Without a stable
    // criterion identity it cannot prove a repeat of a particular criterion.
    Ok(
        if count == 2 && (!p.failed.is_empty() || f["source"] == "verification") {
            Some("封存后发现明确施工缺陷，返工前补监察")
        } else if repeat {
            Some("连续两版同一验收项未过，返工前补独立主控")
        } else {
            None
        },
    )
}

pub(super) fn promote(
    c: &Connection,
    m: &mut Mission,
    lead: &Work,
    reason: &str,
    previous: Value,
) -> Result<()> {
    let s = m.supervision.as_mut().context("缺少分工")?;
    let from = s.count();
    let p = s.adaptive.as_mut().context("未授权动态扩编")?;
    ensure!(
        from < p.max && p.entry.is_none(),
        "已达人数上限或交接尚未完成"
    );
    let (structure, role, stage) = match from {
        2 => ("small", "inspector", "checking"),
        3 if p.fourth_role == "builder" => ("full", "builder", "contributing"),
        3 => ("full", "controller", "responding"),
        _ => bail!("无空缺岗位"),
    };
    p.trigger = if role == "builder" {
        reason.replace("独立主控", "协作施工")
    } else {
        reason.into()
    };
    let reason = p.trigger.clone();
    p.entry = Some(entry::Entry::new(role, previous));
    s.structure = structure.into();
    if role == "controller" {
        s.observations = s.observation(lead);
    }
    launch(c, m, lead, stage, true)?;
    let s = m.supervision.as_ref().unwrap();
    log(
        c,
        m,
        "adaptive.added",
        json!({"from":from,"to":from+1,"reason":reason,"role":role,"work":s.actor(),"lead":lead.id,"leadRev":lead.rev,"controller":lead.id}),
    )
}

pub(super) fn handoff_notice(c: &Connection, m: &mut Mission, lead: &Work) -> Result<()> {
    let mut notice = json!({"lead":lead.id,"rev":lead.rev,"status":"context"});
    let pointer = if !m.supervision.as_ref().unwrap().builder.is_empty() {
        "D 已交协作施工成果，请用 forge_mission_context 读取 contribution，核实授权、内容和验证办法，按实际需要集成并复验。"
    } else {
        "D 已接手内部主控。请读取 forge_mission_context 的 staffing 和 supervision.decision，核对做法和验证要求，继续原范围内施工。"
    };
    if lead.status == "running"
        && !lead.turn.is_empty()
        && !c.query_row(
            "SELECT EXISTS(SELECT 1 FROM commands WHERE work=? AND rev=? AND kind='cancel')",
            params![lead.id, lead.rev],
            |r| r.get::<_, bool>(0),
        )?
    {
        let r = flow::command(
            c,
            lead,
            "steer",
            json!({"turn":lead.turn,"prompt":pointer}),
            None,
        )?;
        notice["op"] = r["op"].clone();
        notice["status"] = json!("queued");
    }
    if flow::terminal(lead) {
        notice["status"] = json!("late");
    }
    m.supervision
        .as_mut()
        .unwrap()
        .adaptive
        .as_mut()
        .unwrap()
        .handoff = notice.clone();
    log(c, m, "adaptive.handoff", notice)
}

pub(super) fn replacement(m: &mut Mission, stage: &str) {
    let s = m.supervision.as_mut().unwrap();
    let Some(p) = s.adaptive.as_mut() else { return };
    let role = match stage {
        "contributing" => "builder",
        "responding" => "controller",
        "checking" => "inspector",
        _ => return,
    };
    if role == "controller" {
        p.handoff = Value::Null;
    }
    if p.entry.is_none() {
        p.trigger = if role == "controller" {
            "主控重试，换新对话重新检查"
        } else {
            "监察重试，换新对话重新检查"
        }
        .into();
        p.entry = Some(entry::Entry::new(role, Value::Null));
    }
}

pub(in crate::mission) fn read_handoff(c: &Connection, m: &mut Mission, w: &Work) -> Result<()> {
    let Some(s) = m.supervision.as_mut() else {
        return Ok(());
    };
    let Some(p) = s.adaptive.as_mut() else {
        return Ok(());
    };
    if p.handoff["lead"] == w.id && p.handoff["rev"] == w.rev && p.handoff["readAt"].is_null() {
        p.handoff["readAt"] = json!(now());
        let stamp = p.handoff.clone();
        log(c, m, "adaptive.read", stamp)?;
    }
    Ok(())
}

// Time, a failed candidate and an explicit order propose a seat. All go
// through promote(), which creates an entry, never a direct assignment.
fn eligible(m: &Mission, s: &State, lead: &Work) -> bool {
    m.phase == "working"
        && s.stage == "working"
        && !s.pending()
        && !s.repair_pending
        && !m.needs_answer
        && m.question_stop.is_null()
        && lead.status == "running"
        && lead.mission == m.id
        && lead.rev == s.rev
        && lead.id == m.lead
        && lead.candidate_seq == 0
        && s.adaptive
            .as_ref()
            .is_some_and(|p| p.entry.is_none() && s.count() < p.max)
}

pub(in crate::mission) fn add_member(
    c: &Connection,
    m: &mut Mission,
    q: &Value,
    lead: &Work,
) -> Result<()> {
    let s = m.supervision.as_ref().context("本次委托没有动态分工")?;
    let p = s.adaptive.as_ref().context("仅可向动态分工委托增员")?;
    ensure!(
        q["confirm"] == true && eligible(m, s, lead) && !store::paused(c)?,
        "当前无法增员，请核实在岗人数、上限、施工状态与未决事项"
    );
    let target = if s.count() == 2 {
        "inspector"
    } else {
        p.fourth_role.as_str()
    };
    ensure!(q["role"] == target, "本次只能增加预定席位 {target}");
    m.epoch += 1;
    promote(c, m, lead, "实际控制方主动增员，先独立审计", Value::Null)
}
