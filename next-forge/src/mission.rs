//! A mission outlives its model turns. Only this layer can transition its Works.
//! Receipts and phase changes commit with the corresponding Work, never with a poll.
use crate::{
    store::{self, Work},
    *,
};
use anyhow::{Context, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

mod agent;
mod assistance;
#[cfg(test)]
mod dependency_tests;
mod early_answer;
mod extension;
#[cfg(test)]
mod extension_tests;
mod flow;
pub(crate) mod interruption;
mod participants;
mod peer;
mod related;
mod supervision;
mod team;
mod timing;
pub(crate) mod verification;
pub(crate) use agent::{tool, tools};
pub(crate) use assistance::{start_digest, unstarted_input};
pub(crate) use flow::tick;
pub(crate) use participants::bind_thread;
pub(crate) use participants::team_window_waiting;
pub(crate) use supervision::{LeadActivity, note_activity};

/// Validate the guaranteed starting roster before dispatching any work.
pub fn team_opening(
    initial: usize,
    review: bool,
    fixes: usize,
    turns: usize,
    peer: bool,
) -> Result<()> {
    team::Team::opening(initial, review, fixes, turns, peer)
}

pub(crate) fn claim_entry(c: &Connection, w: &Work) -> Result<()> {
    if team::marked(w) {
        return team::claim(c, w);
    }
    supervision::claim_entry(c, w)
}
pub(crate) fn check_dispatch(c: &Connection, claimed: &Work, w: &Work) -> Result<()> {
    if team::marked(claimed) {
        return team::dispatch(c, claimed, w);
    }
    supervision::check_dispatch(c, claimed, w)
}

const MAX_FIXES: u64 = 5;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Mission {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    team: Option<team::Team>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    verification: Value,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    attempt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    supervision: Option<supervision::State>,
    id: String,
    lead: String,
    owner: String,
    peer: bool,
    review: bool,
    phase: String,
    parked: String,
    reason: String,
    epoch: u64,
    serial: u64,
    token_hash: String,
    fixes: u64,
    limit: u64,
    reviewer: String,
    verdict: Value,
    // For verified deliveries the reviewer and approving operator have
    // distinct authority. Keep the review intact even after acceptance.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    approval_checks: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    repair_feedback: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    controller_answer: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    early_answer: Option<early_answer::Record>,
    submission: Value,
    incorporated: String,
    integrating: String,
    consult: String,
    collected: bool,
    allow_consult: bool,
    basis: String,
    #[serde(default)]
    needs_answer: bool,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    question_stop: Value,
    questions: u64,
}
impl Mission {
    fn checks(&self) -> &Value {
        if self.phase == "delivered" && !self.verification.is_null() {
            &self.approval_checks
        } else {
            &self.verdict
        }
    }
}

fn required(v: &Value, k: &str, n: usize) -> Result<String> {
    let s = text(v, k).trim();
    ensure!(!s.is_empty() && s.len() <= n, "{k} 必填且不超过 {n} 字节");
    Ok(s.to_owned())
}
fn flag(v: &Value, k: &str, default: bool) -> Result<bool> {
    v.get(k).map_or(Ok(default), |b| {
        b.as_bool().context(format!("{k} 应为布尔值"))
    })
}
fn load(c: &Connection, key: &str) -> Result<Mission> {
    let body: String = c
        .query_row("SELECT body FROM missions WHERE id=?", [key], |r| r.get(0))
        .context("委托不存在")?;
    Ok(serde_json::from_str(&body)?)
}
fn save(c: &Connection, m: &mut Mission) -> Result<()> {
    if let Some(t) = m.team.as_mut() {
        t.fence(m.epoch);
    }
    team::Team::reconcile(c, m)?;
    early_answer::invalidate_if_changed(c, m)?;
    // A follow schedules inspection before committing its new decision epoch.
    if let Some(s) = &mut m.supervision {
        s.bind_input(&m.phase, m.epoch);
    }
    m.serial += 1;
    c.execute("INSERT INTO missions(id,phase,body,updated) VALUES(?,?,?,?) ON CONFLICT(id) DO UPDATE SET phase=excluded.phase,body=excluded.body,updated=excluded.updated",
        params![m.id,m.phase,serde_json::to_string(m)?,now()])?;
    Ok(())
}
fn log(c: &Connection, m: &Mission, event: &str, data: Value) -> Result<()> {
    let body = json!({"event":event,"at":now(),"epoch":m.epoch,"phase":m.phase,"data":data});
    c.execute(
        "INSERT INTO mission_log(mission,body) VALUES(?,?)",
        params![m.id, body.to_string()],
    )?;
    Ok(())
}
fn history(c: &Connection, m: &Mission, limit: u64) -> Result<Vec<Value>> {
    let mut st =
        c.prepare("SELECT seq,body FROM mission_log WHERE mission=? ORDER BY seq DESC LIMIT ?")?;
    let mut rows = st.query(params![m.id, limit])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let mut v: Value = serde_json::from_str(&r.get::<_, String>(1)?)?;
        v["seq"] = json!(r.get::<_, i64>(0)?);
        out.push(v);
    }
    out.reverse();
    Ok(out)
}
// Only decoding a single row can make it unavailable. SQL failures must
// still reach the caller. Commands and tool grants continue to use load().
fn scheduling_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Option<Mission>> {
    let (Ok(id), Ok(phase), Ok(body)) = (
        row.get_ref(0)?.as_str(),
        row.get_ref(1)?.as_str(),
        row.get_ref(2)?.as_str(),
    ) else {
        return Ok(None);
    };
    let Ok(m) = serde_json::from_str::<Mission>(body) else {
        return Ok(None);
    };
    Ok((m.id == id && m.phase == phase && !m.lead.is_empty()).then_some(m))
}

fn scheduling_mission(c: &Connection, key: &str) -> Result<Option<Mission>> {
    let mut st = c.prepare_cached("SELECT id,phase,body FROM missions WHERE id=?")?;
    Ok(st.query_row([key], scheduling_row).optional()?.flatten())
}

// Keep just the role assignments in a queue snapshot, not review reports.
pub(crate) struct Roster {
    team: Option<team::Queue>,
    phase: String,
    lead: String,
    reviewer: String,
    consult: String,
    supervision: Option<supervision::Assignment>,
}

impl Roster {
    fn from_mission(m: Mission) -> Self {
        Self {
            team: m.team.as_ref().map(team::Queue::from_team),
            phase: m.phase,
            lead: m.lead,
            reviewer: m.reviewer,
            consult: m.consult,
            supervision: m.supervision.map(|s| s.assignment()),
        }
    }

    pub(crate) fn read(c: &Connection, key: &str) -> Result<Option<Self>> {
        let Some(m) = scheduling_mission(c, key)? else {
            return Ok(None);
        };
        let mut roster = Self::from_mission(m);
        if let Some(t) = &mut roster.team {
            t.capacity(c, &roster.reviewer)?;
        }
        Ok(Some(roster))
    }

    pub(crate) fn active(&self, w: &Work) -> bool {
        if let Some(t) = &self.team {
            return t.active(w, &self.phase, &self.lead, &self.reviewer);
        }
        if let Some(s) = &self.supervision {
            match w.duty.as_str() {
                "lead" if !s.can_build() => return false,
                "inspector" | "controller" | "builder" => {
                    return self.phase == "working" && s.assigned(w);
                }
                _ => {}
            }
        }
        match w.duty.as_str() {
            "lead" => self.phase == "working" && w.id == self.lead,
            "review" => self.phase == "reviewing" && w.id == self.reviewer,
            "consult" => self.phase == "working" && w.id == self.consult,
            _ => false,
        }
    }
}

pub(crate) fn active(c: &Connection, w: &Work) -> Result<bool> {
    Ok(w.mission.is_empty() || Roster::from_mission(load(c, &w.mission)?).active(w))
}

// Keep mission metadata internal. Dispatch must use the same read-only
// attachment verification as pickup, never the publishing path.
pub(crate) struct Attachment(Mission);

impl Attachment {
    pub fn registration(&self) -> &Value {
        &self.0.submission
    }

    pub fn verify(&self, w: &Work) -> Result<()> {
        peer::verify_attached(&self.0, w)
    }

    pub fn versions_dir(&self) -> Result<PathBuf> {
        peer::versions_dir(&self.0)
    }
}

// A delivered lead is no longer active. Its structured approval and the
// mission's delivery decision were committed together by flow::release.
pub(crate) fn check_delivery(
    c: &Connection,
    w: &Work,
    proof: &Value,
) -> Result<Option<Attachment>> {
    ensure!(
        w.duty == "lead"
            && !w.mission.is_empty()
            && w.release_rules
                .as_ref()
                .is_some_and(|rules| rules.structured),
        "委托主工作缺少身份或结构化验收条件"
    );
    let body: String = c.query_row(
        "SELECT body FROM missions WHERE id=? AND phase='delivered'",
        [&w.mission],
        |row| row.get(0),
    )?;
    let m: Mission = serde_json::from_str(&body)?;
    verification::passed(c, &m, w)?;
    participants::require_coverage(c, &m)?;
    ensure!(
        m.id == w.mission
            && m.lead == w.id
            && m.phase == "delivered"
            && proof["basis"] == m.basis
            && &proof["checks"] == m.checks(),
        "委托交付与验收许可不一致"
    );
    // An attachment cannot be dropped or substituted in the mutable mission
    // row. Compare with the registration frozen by flow::release, including
    // the version even when two submissions contain the same bytes.
    let delivered: Option<String> = c
        .query_row(
            "SELECT body FROM mission_log WHERE mission=? AND CASE WHEN json_valid(body)
         THEN json_extract(body,'$.event')='delivered' END ORDER BY seq DESC LIMIT 1",
            [&m.id],
            |row| row.get(0),
        )
        .optional()?;
    let record: Value = delivered
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?
        .unwrap_or_default();
    let detail = &record["data"]["detail"];
    if !m.verification.is_null() {
        ensure!(detail["attempt"] == m.attempt, "交付复验尝试不一致");
    }
    if !m.peer {
        ensure!(
            m.submission.is_null() && m.incorporated.is_empty() && detail["submission"].is_null(),
            "委托外部成果约定不一致"
        );
        return Ok(None);
    }
    ensure!(
        m.submission.is_object()
            && m.submission["sha256"] == m.incorporated
            && detail["submission"] == m.submission
            && detail["seq"] == w.candidate_seq
            && detail["approval"] == w.approval_seq,
        "外部成果登记与批准的交付不一致"
    );
    Ok(Some(Attachment(m)))
}

fn member(c: &Connection, key: &str) -> Result<Value> {
    if key.is_empty() {
        return Ok(Value::Null);
    }
    let w = store::load(c, key)?;
    Ok(
        json!({"id":w.id,"rev":w.rev,"status":w.status,"plan":w.plan,"reply":clip(&w.reply,8192),
              "error":w.error,"path":w.path,"turn":w.turn,"duty":w.duty,
              "execution":interruption::execution(c,&w)?}),
    )
}

fn public(c: &Connection, m: &Mission) -> Result<Value> {
    let lead = store::load(c, &m.lead)?;
    let rework_blocker = if !m.needs_answer && m.phase == "blocked" {
        flow::rework_gate(m, &lead).map_or_else(|| flow::lead_blocker(c, m, &lead), Ok)?
    } else {
        Value::Null
    };
    // A paused amendment invalidates the basis before the next lead turn.
    // Never describe the previous folder as containing the new attachment.
    let candidate = if lead.candidate_seq == 0 || m.basis.is_empty() {
        Value::Null
    } else {
        json!({"seq":lead.candidate_seq,"digest":lead.digest,"path":lead.published,
               "criteria":lead.release_rules.as_ref().context("验收契约缺失")?.criteria,
               "approval":lead.approval_seq,"submission":m.submission["sha256"]})
    };
    let mut view = json!({"id":m.id,"epoch":m.epoch,"phase":m.phase,"owner":m.owner,"mode":lead.mode,
        "goal":lead.goal,"peer":m.peer,"review":m.review,"reason":m.reason,"lead":member(c,&m.lead)?,
        "reviewer":member(c,&m.reviewer)?,"consult":member(c,&m.consult)?,"submission":m.submission,
        "fixes":m.fixes,"maxFixes":m.limit,"candidate":candidate,"checks":m.checks(),
        "extension":extension::offer(c,m,&lead),
        "help":assistance::pending(c,m,&lead)?,"reviewDecisions":assistance::decisions(c,m)?,
        "questionStop":m.question_stop,"reworkBlocker":rework_blocker,
        "questions":m.questions,"maxQuestions":assistance::MAX_QUESTIONS,
        "history":history(c,m,100)?,"allowConsult":m.allow_consult,"needsAnswer":m.needs_answer});
    if let Some(answer) = &m.early_answer {
        view["earlyAnswer"] = answer.receipt();
    }
    if view["help"].is_object() {
        view["help"]["canQueueAnswer"] = json!(early_answer::offered(c, m, &lead)?);
    }
    if !m.verification.is_null() {
        view["reviewChecks"] = m.verdict.clone();
    }
    supervision::present(c, m, &lead, &mut view)?;
    if m.team.is_some() {
        view["structure"] = json!("team");
        view["team"] = team::status(c, m, &lead)?;
    }
    verification::present(c, m, &lead, &mut view);
    Ok(view)
}

fn create(c: &Connection, q: &Value, version: Option<&driver::goal::Version>) -> Result<Mission> {
    let owner = q
        .get("owner")
        .map_or(Some("codex"), Value::as_str)
        .context("请指定主控")?;
    ensure!(matches!(owner, "codex" | "external"), "无效主控");
    let mode = text(q, "mode");
    ensure!(matches!(mode, "copy" | "lab"), "只支持 copy 或 lab");
    ensure!(mode == "lab" || q["confirm"] == true, "真实副本须明确确认");
    let limit = q
        .get("maxFixes")
        .map_or(Some(2), Value::as_u64)
        .filter(|n| *n <= MAX_FIXES)
        .context("maxFixes 可为 0 至 5")?;
    let mut rules = match q.get("releaseRules") {
        Some(r) if r.is_object() => r.clone(),
        None if mode == "lab" => json!({"criteria":["演练产物通过指定的复核"]}),
        _ => bail!("请给出 releaseRules.criteria"),
    };
    rules["structured"] = json!(true);
    let held = flag(q, "held", false)?;
    ensure!(
        ["waits", "waitFor", "waitRev"]
            .iter()
            .all(|k| q.get(*k).is_none()),
        "请通过普通工作的 new 或 schedule 设置前置"
    );
    let mut m = Mission {
        verification: verification::select(q)?,
        id: id(),
        epoch: 1,
        owner: owner.into(),
        limit,
        phase: if held { "held" } else { "working" }.into(),
        peer: flag(q, "peer", false)?,
        review: flag(q, "review", true)?,
        allow_consult: flag(q, "allowConsult", false)?,
        ..Default::default()
    };
    let prompt = if mode == "lab" && text(q, "prompt").is_empty() {
        "本地演练，交付桌面演示检查记录。".to_owned()
    } else {
        required(q, "prompt", 65536)?
    };
    let mut req = json!({"cmd":"new","op":id(),"mode":mode,"model":q["model"],"project":q["project"],
        "prompt":prompt,"profile":agent::instructions(&m),"confirm":q["confirm"],"releaseRules":rules,"held":held});
    if !m.verification.is_null() && mode == "lab" {
        req["labSeed"] = q["labSeed"].clone();
    }
    if q["structure"] == "team" {
        let t = team::configure(&m, q, &prompt, version.context("缺少 Goal 版本")?)?;
        req["profile"] = json!(team::lead_profile(&m));
        m.team = Some(t);
    } else {
        ensure!(
            q.get("teamTurns").is_none()
                && q.get("windowTurns").is_none()
                && q.get("teamDeadlineAt").is_none()
                && q.get("teamEstimatesMs").is_none()
                && q.get("initialDuties").is_none(),
            "开工岗位、回合上限、整单期限与分项估时只用于 team"
        );
        m.supervision = supervision::configure(&m, q, &prompt, version)?;
    }
    if let Some(version) = version {
        version.save(c)?;
    }
    if let Some(s) = &m.supervision {
        req["profile"] = json!(s.lead_profile(&m));
    }
    for k in ["changeScope", "memoryMiB", "timeLimitMs", "guard"] {
        if let Some(v) = q.get(k) {
            req[k] = v.clone()
        }
    }
    let result = store::new_member(c, &req, &m.id, "lead", version.map(|v| v.digest.as_str()))?;
    m.lead = required(&result, "id", 100)?;
    log(
        c,
        &m,
        "created",
        json!({"lead":m.lead,"owner":m.owner,"maxFixes":m.limit,"review":m.review,"mode":mode,
               "verification":m.verification}),
    )?;
    supervision::begin(c, &mut m)?;
    if m.team.is_some() {
        team::begin(c, &mut m, q)?;
    }
    Ok(m)
}
// Authentication is scoped to this daemon's trusted local operator, or to one
// revocable external capability. Never infer authority from a model's actor label.
fn authorize(m: &Mission, q: &Value, action: &str) -> Result<()> {
    if q.get("token").is_none() {
        return Ok(());
    }
    let s = required(q, "token", 128)?;
    ensure!(m.token_hash == hash(&s), "外部凭证无效或已收回");
    ensure!(
        !matches!(
            action,
            "bind" | "handoff" | "revoke" | "resolve" | "check-copy" | "confirm-copy"
        ) && (m.owner == "external" || (m.peer && matches!(action, "status" | "submit" | "post"))),
        "未授予该事项决定权"
    );
    Ok(())
}
fn prior(c: &Connection, op: &str, sig: &str) -> Result<Option<Value>> {
    let row = c
        .query_row(
            "SELECT signature,body FROM mission_ops WHERE id=?",
            [op],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    if let Some((old, receipt)) = row {
        ensure!(sig == old, "同一操作号不能用于不同请求");
        return Ok(Some(serde_json::from_str(&receipt)?));
    }
    Ok(None)
}
pub(crate) fn call(q: &Value) -> Result<Value> {
    let view = execute(q)?;
    if q["cmd"] == "mission" && q["action"] == "timing" {
        return Ok(view);
    }
    wake(view)
}

// Commit the decision independently of the host wakeup. A failed wake can
// always be retried with the same operation and receipt.
fn execute(q: &Value) -> Result<Value> {
    let new = text(q, "cmd") == "mission_new";
    let action = if new { "new" } else { text(q, "action") };
    let key = text(q, "id");
    let read = store::db()?;
    if action == "list" {
        ensure!(q.get("token").is_none(), "外部接入只能查看本委托");
        let mut st = read.prepare(
            "SELECT id,phase,body,updated FROM missions ORDER BY updated DESC LIMIT 200",
        )?;
        let mut rows = st.query([])?;
        let mut out = vec![];
        while let Some(r) = rows.next()? {
            let Some(m) = scheduling_row(r)? else {
                continue;
            };
            let Some(w) = store::available(&read, &m.lead)? else {
                out.push(json!({"id":m.id,"epoch":m.epoch,"phase":m.phase,"owner":m.owner,
                    "goal":"负责人工作记录缺失或损坏","lead":m.lead,"mode":"","invalidWork":true,"updated":r.get::<_,i64>(3)?}));
                continue;
            };
            out.push(
                json!({"id":m.id,"epoch":m.epoch,"phase":m.phase,"owner":m.owner,"goal":w.title,
                "lead":w.id,"mode":w.mode,"needsAnswer":m.needs_answer,
                "answerQueued":early_answer::queued(&m),
                "structure":if m.team.is_some(){Some("team")}else{m.supervision.as_ref().map(|s|s.structure.as_str())},
                "adaptive":m.supervision.as_ref().and_then(|s|s.adaptive_summary()),"updated":r.get::<_,i64>(3)?}),
            );
        }
        return Ok(json!(out));
    }
    ensure!(!new || q.get("token").is_none(), "外部入口不能新建委托");
    if !new {
        let tx = read.unchecked_transaction()?;
        let m = load(&tx, key)?;
        authorize(&m, q, action)?;
        if action == "timing" {
            ensure!(
                q.as_object().is_some_and(|args| args
                    .keys()
                    .all(|k| matches!(k.as_str(), "cmd" | "action" | "id" | "token"))),
                "耗时查询只接受委托编号"
            );
            return timing::snapshot(&tx, &m);
        }
        if action == "check-copy" {
            return assistance::check_copy(&tx, &m);
        }
        if matches!(action, "status" | "pickup") {
            let mut view = public(&tx, &m)?;
            if q.get("token").is_some() && m.owner != "external" {
                view["extension"] = Value::Null;
                if view["help"].is_object() {
                    view["help"]["canAnswer"] = json!(false);
                    view["help"]["canQueueAnswer"] = json!(false);
                }
            }
            if action == "pickup" {
                participants::require_coverage(&tx, &m)?;
                ensure!(
                    matches!(m.phase.as_str(), "ready" | "delivered"),
                    "没有可取的当前封存候选"
                );
                let lead = store::load(&tx, &m.lead)?;
                let proof = flow::packet(&tx, &m, &lead)?;
                ensure!(
                    proof["ready"] == true
                        || (m.phase == "delivered" && &proof["approvedChecks"] == m.checks()),
                    "版本或审批记录已改变，拒绝交还"
                );
                view["candidate"]["verified"] = json!(true);
            }
            tx.commit()?;
            if action == "pickup" {
                let current = load(&read, key)?;
                ensure!(
                    current.epoch == m.epoch,
                    "核对期间委托状态已变化，请重新取件"
                );
                if !m.verification.is_null() {
                    ensure!(
                        current.serial == m.serial && current.attempt == m.attempt,
                        "取件期间复验已变化"
                    );
                    verification::passed(&read, &current, &store::load(&read, &current.lead)?)?;
                }
            }
            return Ok(view);
        }
    }
    let op = required(q, "op", 100)?;
    let sig = hash(q.to_string());
    let snapshot = read.unchecked_transaction()?;
    if let Some(v) = prior(&snapshot, &op, &sig)? {
        if !new {
            authorize(&load(&snapshot, key)?, q, action)?;
        }
        ensure!(action != "bind", "凭证仅显示一次，请使用新操作号重新绑定");
        return Ok(v);
    }
    let packet = if action == "confirm-copy" {
        let m = load(&snapshot, key)?;
        authorize(&m, q, action)?;
        Some(assistance::check_copy(&snapshot, &m)?)
    } else if matches!(action, "answer" | "rework") {
        let m = load(&snapshot, key)?;
        authorize(&m, q, action)?;
        Some(assistance::prepare(&snapshot, &m, q)?)
    } else if matches!(action, "extend" | "advise") {
        let m = load(&snapshot, key)?;
        authorize(&m, q, action)?;
        Some(extension::prepare(&snapshot, &m, q)?)
    } else if action == "reverify" {
        let m = load(&snapshot, key)?;
        authorize(&m, q, action)?;
        Some(verification::prepare_retry(&snapshot, &m, q)?)
    } else if action == "approve" {
        let m = load(&snapshot, key)?;
        ensure!(
            m.phase == "ready" && q["confirm"] == true,
            "需确认当前待验收候选"
        );
        let w = store::load(&snapshot, &m.lead)?;
        ensure!(q["seq"] == w.candidate_seq, "候选已变化");
        Some(flow::packet(&snapshot, &m, &w)?)
    } else {
        None
    };
    snapshot.commit()?;
    // Pin once before acquiring the writer. Later roles and retries use the mission.
    let version = if new && q.get("structure").is_some() {
        Some(driver::goal::Version::select(profiles::mission_goal(
            &read,
        ))?)
    } else {
        None
    };
    store::tx(|c| {
        if !new {
            authorize(&load(c, key)?, q, action)?;
        }
        if let Some(v) = prior(c, &op, &sig)? {
            ensure!(action != "bind", "凭证仅显示一次，请使用新操作号重新绑定");
            return Ok(v);
        }
        let mut m = if new {
            create(c, q, version.as_ref())?
        } else {
            load(c, key)?
        };
        let mut token = None;
        if !new {
            ensure!(q["epoch"] == m.epoch, "委托授权或版本已变化，请重新读取");
            if action == "bind" {
                ensure!(
                    (m.owner == "external" || m.peer) && m.phase != "cancelled",
                    "此委托尚未开放外部工作"
                );
                let secret = format!("{}{}", id(), id());
                m.token_hash = hash(&secret);
                token = Some(secret);
                m.epoch += 1;
                log(c, &m, "bound", Value::Null)?;
            } else {
                flow::change(c, &mut m, q, packet.as_ref())?;
            }
        }
        save(c, &mut m)?;
        let mut result = json!({"id":m.id,"lead":m.lead,"epoch":m.epoch,"phase":m.phase,"op":op});
        if m.team.is_some() {
            result["structure"] = json!("team");
            result["team"] = team::status(c, &m, &store::load(c, &m.lead)?)?;
        }
        if action == "queue-answer" {
            result["earlyAnswer"] = m
                .early_answer
                .as_ref()
                .context("缺少提前答复回执")?
                .receipt();
        }
        if !m.verification.is_null() {
            result["verification"] = m.verification.clone();
            result["attempt"] = json!(m.attempt);
        }
        if let Some(s) = &m.supervision {
            result["structure"] = json!(s.structure);
            if let Some(summary) = s.adaptive_summary() {
                result["adaptive"] = summary;
            }
        }
        if matches!(action, "extend" | "advise" | "answer" | "rework") {
            if action == "extend" {
                result["added"] = q["add"].clone();
            }
            if matches!(action, "extend" | "advise") {
                result["seq"] = q["seq"].clone();
            }
            result["fixes"] = json!(m.fixes);
            result["maxFixes"] = json!(m.limit);
            result["rev"] = json!(store::load(c, &m.lead)?.rev);
        }
        if matches!(action, "advise" | "answer") {
            result["request"] = json!(m.questions);
            if action == "answer" && m.controller_answer["source"] == "supervision" {
                result["source"] = json!("supervision");
            }
        }
        c.execute(
            "INSERT INTO mission_ops VALUES(?,?,?)",
            params![op, sig, result.to_string()],
        )?;
        if let Some(secret) = token {
            result["token"] = json!(secret)
        }
        Ok(result)
    })
}
fn wake(v: Value) -> Result<Value> {
    if matches!(text(&v, "phase"), "working" | "reviewing" | "verifying") {
        engine::ensure_running()?
    }
    Ok(v)
}
