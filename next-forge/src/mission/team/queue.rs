//! A queue snapshot is read again inside the serialized claim transaction.
//! A token buys one model turn, not a dollar amount or a provider request.
use super::*;

// Match the runner's host-wide limit; a mission can never use over four
// of those slots. Other missions may be occupying some of them right now.
fn host_limit() -> usize {
    std::env::var("NEXT_FORGE_PARALLEL")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(4)
        .clamp(1, 32)
}

pub(super) fn parallel_limit() -> usize {
    host_limit().min(4)
}

pub(super) fn host_free(c: &Connection) -> Result<usize> {
    let mut stmt = c.prepare_cached(
        "SELECT COUNT(*) FROM works WHERE status IN ('starting','running','stopping','publishing')",
    )?;
    let busy: usize = stmt.query_row([], |r| r.get(0))?;
    Ok(host_limit().saturating_sub(busy))
}
pub(in crate::mission) fn marked(w: &Work) -> bool {
    !w.mission.is_empty() && w.profile.starts_with("[NEXT-FORGE:team:")
}

pub(in crate::mission) struct Queue {
    pub(super) jobs: Vec<String>,
    all: Vec<String>,
    allow_lead: bool,
    v2: bool,
    open: bool,
}

impl Queue {
    pub(in crate::mission) fn from_team(t: &Team) -> Self {
        let at = now();
        Self {
            jobs: t
                .pending
                .iter()
                .filter_map(|i| t.members.get(*i).map(|x| x.work.clone()))
                .collect(),
            all: t.members.iter().map(|x| x.work.clone()).collect(),
            allow_lead: matches!(t.stage.as_str(), "working" | "audit" | "correcting")
                || (t.must_accept && t.stage == "handoff"),
            v2: t.v2,
            open: t.stage != "blocked"
                && !t.expired(at)
                && t.used.len() < t.turns
                && t.recent(at) < t.window,
        }
    }
    pub(in crate::mission) fn capacity(&mut self, c: &Connection, reviewer: &str) -> Result<()> {
        if !self.open {
            return Ok(());
        }
        let mut n = 0;
        let mut stmt = c.prepare_cached("SELECT status FROM works WHERE id=?")?;
        for key in self
            .all
            .iter()
            .map(|s| s.as_str())
            .chain(std::iter::once(reviewer))
            .filter(|s| !s.is_empty())
        {
            let state: String = stmt.query_row([key], |r| r.get(0))?;
            if matches!(state.as_str(), "starting" | "running" | "stopping") {
                n += 1;
            }
        }
        self.open = n < 4 && (!self.v2 || host_free(c)? > 0);
        Ok(())
    }
    pub(in crate::mission) fn active(
        &self,
        w: &Work,
        phase: &str,
        lead: &str,
        reviewer: &str,
    ) -> bool {
        if !marked(w) || (w.status == "queued" && !self.open) {
            return false;
        }
        match w.duty.as_str() {
            "lead" => {
                phase == "working"
                    && w.id == lead
                    && (!matches!(w.status.as_str(), "queued" | "starting") || self.allow_lead)
            }
            "builder" => phase == "working" && w.parent == lead && self.jobs.contains(&w.id),
            "review" => phase == "reviewing" && w.id == reviewer && w.parent == lead,
            _ => false,
        }
    }
}

pub(in crate::mission) fn claim(c: &Connection, w: &Work) -> Result<()> {
    if w.status != "starting" {
        return Ok(());
    }
    let mut m = load(c, &w.mission)?;
    let t = m.team.as_mut().context("缺少动态组队")?;
    ensure!(!t.expired(now()), "整单截止时间已到，不再领取新回合");
    let mut q = Queue::from_team(t);
    q.capacity(c, &m.reviewer)?;
    ensure!(
        q.open && q.active(w, &m.phase, &m.lead, &m.reviewer),
        "本单工作名额或回合额度已变化"
    );
    ensure!(
        !t.v2 || t.locked.get(&w.id) == Some(&w.rev),
        "本轮尚未锁定预算，或已由其他实例领取"
    );
    t.claims.insert(
        w.id.clone(),
        (w.instance.clone(), w.rev, m.epoch, t.version),
    );
    let claimed_at = now();
    if t.v2 && t.obligation["work"] == w.id && t.obligation["claimedAt"].is_null() {
        t.obligation["claimedAt"] = json!(claimed_at);
        if let Some(queued) = t.obligation["queuedAt"].as_i64() {
            t.obligation["queueMs"] = json!((claimed_at - queued).max(0));
        }
    }
    t.used.push(claimed_at);
    save(c, &mut m)
}

pub(in crate::mission) fn check_claim(m: &Mission, w: &Work) -> Result<()> {
    let t = m.team.as_ref().context("缺少组队记录")?;
    let (inst, rev, epoch, version) = t.claims.get(&w.id).context("尚未领取该任务")?;
    ensure!(
        marked(w)
            && w.mission == m.id
            && *inst == w.instance
            && !inst.is_empty()
            && *rev == w.rev
            && *epoch == m.epoch
            && (w.duty == "lead" || *version == t.version),
        "成员领取记录、授权轮次或分工已变更"
    );
    Ok(())
}
pub(in crate::mission) fn dispatch(c: &Connection, claimed: &Work, w: &Work) -> Result<()> {
    let m = load(c, &claimed.mission)?;
    ensure!(
        !m.team.as_ref().is_some_and(|t| t.expired(now())),
        "整单截止时间已到，禁止发送新回合"
    );
    ensure!(
        w.id == claimed.id
            && w.duty == claimed.duty
            && w.parent == claimed.parent
            && w.instance == claimed.instance
            && w.rev == claimed.rev
            && w.status == "starting"
            && !w.sent
            && !store::paused(c)?
            && active(c, w)?,
        "组队成员启动已失效"
    );
    check_claim(&m, w)
}
