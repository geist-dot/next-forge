//! One ledger for team starts, membership changes, retries and sealed reviews.
//! Identity slots survive retirement. Only unassigned work can be released.
use super::*;

const CAP: usize = 8;
const REGULAR: usize = 6;
const DEDICATED: usize = CAP - REGULAR;

#[cfg(test)]
mod tests;

/// The process timeLimitMs is a kill switch for one worker, never an ETA
/// or a mission deadline. Only the controller's explicit millisecond inputs
/// may add time to a forecast. Missing estimates leave a lower bound.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Schedule {
    deadline_at: Option<i64>,
    estimates_ms: BTreeMap<String, i64>,
}

impl Schedule {
    pub(super) fn read(q: &Value, m: &Mission, initial: usize, window: usize) -> Result<Self> {
        let at = now();
        let mut schedule = Self::default();
        if let Some(deadline) = q.get("teamDeadlineAt") {
            let d = deadline
                .as_i64()
                .context("teamDeadlineAt 须为 Unix 毫秒整数")?;
            ensure!(d > at, "整单截止时间已到，不能开工");
            schedule.deadline_at = Some(d);
        }
        if let Some(estimates) = q.get("teamEstimatesMs") {
            for (role, value) in estimates
                .as_object()
                .context("teamEstimatesMs 须为分项耗时对象")?
            {
                ensure!(
                    matches!(role.as_str(), "lead" | "member" | "audit" | "review"),
                    "未知估时项 {role}"
                );
                let ms = value
                    .as_i64()
                    .filter(|n| *n > 0)
                    .with_context(|| format!("{role} 估时须为正整数毫秒"))?;
                schedule.estimates_ms.insert(role.clone(), ms);
            }
        }
        if schedule.deadline_at.is_some() {
            let mut f = schedule.forecast(at, &[], window);
            for _ in 1..initial {
                f.parallel("member");
            }
            f.parallel("lead");
            if initial > 1 {
                f.then("lead");
            }
            if m.peer {
                f.then("lead");
            }
            f.finish(m.review, false, m.limit as usize);
            f.check()?;
        }
        Ok(schedule)
    }

    fn forecast(&self, at: i64, used: &[i64], window: usize) -> Forecast<'_> {
        let mut starts: Vec<_> = used
            .iter()
            .copied()
            .filter(|v| *v > at.saturating_sub(600_000))
            .collect();
        starts.sort_unstable();
        Forecast {
            schedule: self,
            lanes: vec![at; queue::parallel_limit()],
            starts,
            window,
            at,
            incomplete: false,
            jobs: Vec::new(),
        }
    }
}

// A batch can occupy several lanes. Follow-ups (integration, independent
// review, repair, fresh review) begin only after all their predecessors.
struct Forecast<'a> {
    schedule: &'a Schedule,
    lanes: Vec<i64>,
    starts: Vec<i64>,
    window: usize,
    at: i64,
    incomplete: bool,
    jobs: Vec<(&'static str, i64, i64)>,
}

impl Forecast<'_> {
    fn duration(&mut self, role: &str) -> i64 {
        if let Some(ms) = self.schedule.estimates_ms.get(role) {
            return *ms;
        }
        self.incomplete = true;
        0
    }

    fn end(&self) -> i64 {
        *self.lanes.iter().max().unwrap()
    }

    fn active(&mut self, role: &'static str, since: i64) {
        let expected = self.duration(role);
        let until = since.saturating_add(expected);
        self.incomplete |= since <= 0 || since > self.at || until <= self.at;
        if since > 0 && since <= self.at {
            let lane = self.lanes.iter_mut().min().unwrap();
            *lane = (*lane).max(until);
        }
    }

    fn parallel(&mut self, role: &'static str) {
        let ms = self.duration(role);
        let lane = self.lanes.iter_mut().min().unwrap();
        let mut start = *lane;
        if let Some(i) = self.starts.len().checked_sub(self.window) {
            start = start.max(self.starts[i].saturating_add(600_000));
        }
        *lane = start.saturating_add(ms);
        self.starts.push(start);
        self.jobs.push((role, start, *lane));
    }

    fn then(&mut self, role: &'static str) {
        let end = self.end();
        self.lanes.fill(end);
        self.parallel(role);
    }

    fn finish(&mut self, review: bool, current: bool, fixes: usize) {
        if review && !current {
            self.then("review");
        }
        for _ in 0..fixes {
            self.then("lead");
            if review {
                self.then("review");
            }
        }
    }

    fn check(&self) -> Result<()> {
        if let Some(deadline) = self.schedule.deadline_at {
            ensure!(self.at < deadline, "整单截止时间已到，停止派单");
            let end = self.end();
            ensure!(
                end <= deadline && self.jobs.last().is_none_or(|j| j.1 < deadline),
                "按滚动窗口、并发和已给估时，受保护的修正及独立终审无法在截止时间前完成，至少还缺 {} 毫秒",
                end.saturating_sub(deadline).max(1)
            );
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Plan {
    regular: usize,
    assigned: usize,
    fixes: usize,
    review: bool,
    current: bool,
    used: usize,
    locked: usize,
    other: usize,
    limit: usize,
}
impl Plan {
    fn reserve(self) -> usize {
        if self.review {
            self.fixes + usize::from(!self.current)
        } else {
            0
        }
    }
    fn regular_limit(self) -> usize {
        CAP.saturating_sub(DEDICATED.max(self.assigned + self.reserve()))
    }
    fn required(self) -> usize {
        self.other + self.fixes + self.reserve()
    }
    fn total(self) -> usize {
        self.used + self.locked + self.required()
    }
    fn validate(self) -> Result<()> {
        let needed = self.regular + DEDICATED.max(self.assigned + self.reserve());
        ensure!(
            needed <= CAP,
            "常规 {} 个，独立终审已派 {} 个、预留 {} 个，整单上限 {} 个，缺 {} 个对话",
            self.regular,
            self.assigned,
            self.reserve(),
            CAP,
            needed - CAP
        );
        ensure!(
            self.total() <= self.limit,
            "整单回合不足，已领取 {}、已锁定 {}、仍需 {}（含修正 {}、独立终审 {}），上限 {}，缺 {} 个回合",
            self.used,
            self.locked,
            self.required(),
            self.fixes,
            self.reserve(),
            self.limit,
            self.total() - self.limit
        );
        Ok(())
    }
}

impl Team {
    pub(in crate::mission) fn deadline(&self) -> Option<i64> {
        self.schedule.deadline_at.filter(|_| self.v2)
    }

    pub(in crate::mission) fn expired(&self, at: i64) -> bool {
        self.deadline().is_some_and(|deadline| at >= deadline)
    }

    pub(in crate::mission) fn opening(
        initial: usize,
        review: bool,
        fixes: usize,
        turns: usize,
        peer: bool,
    ) -> Result<()> {
        ensure!(
            (1..=REGULAR).contains(&initial)
                && fixes <= MAX_FIXES as usize
                && (1..=4096).contains(&turns),
            "起步人数、修正次数或回合额度超出范围"
        );
        ensure!(initial == 1 || review, "多人委托必须保留独立终审");
        Plan {
            regular: initial,
            assigned: 0,
            fixes,
            review,
            current: false,
            used: 0,
            locked: 0,
            other: initial + usize::from(initial > 1) + usize::from(peer),
            limit: turns,
        }
        .validate()
    }

    pub(in crate::mission) fn review_limit(&self) -> usize {
        if self.v2 {
            CAP.saturating_sub(self.members.len())
        } else {
            DEDICATED
        }
    }

    // A replacement attachment can arrive after the current lead turn. Once its
    // dedicated follow is queued, the same turn is represented in locked/used.
    fn peer_turn(m: &Mission) -> usize {
        let digest = text(&m.submission, "sha256");
        usize::from(
            m.peer && (digest.is_empty() || (m.incorporated != digest && m.integrating != digest)),
        )
    }

    fn plan(&self, m: &Mission) -> Plan {
        let closed = matches!(m.phase.as_str(), "cancelled" | "delivered");
        Plan {
            regular: self.members.len(),
            assigned: self.reviews,
            fixes: if closed {
                0
            } else {
                m.limit.saturating_sub(m.fixes) as usize
            },
            review: !closed && (m.review || self.incoming()),
            // No report survived an interrupted review. The old allocation
            // stays spent until an authorised recovery proves otherwise.
            current: !m.reviewer.is_empty()
                && !(m.verdict.is_null()
                    && (m.phase == "blocked" || (m.phase == "paused" && m.parked == "blocked"))),
            used: self.used.len(),
            locked: if closed { 0 } else { self.locked.len() },
            other: if closed { 0 } else { Self::peer_turn(m) },
            limit: self.turns,
        }
    }

    fn planned_stage(&self) -> &str {
        if self.stage == "blocked" {
            &self.retry_stage
        } else {
            &self.stage
        }
    }

    // The prospective action replaces the outstanding work of its own stage.
    // For a snapshot, count only the work that has not been put on the queue.
    fn outstanding(&self, m: &Mission) -> usize {
        if matches!(m.phase.as_str(), "cancelled" | "delivered") {
            return 0;
        }
        match self.planned_stage() {
            "audit" | "decision" | "correction" if self.incoming() => 2, // trial + integration
            "correcting" if self.incoming() => 3,                        // also independent recheck
            "internal" | "escalated" => 1,
            "handoff" => 1 + usize::from(self.must_accept && self.ack_turn == 0),
            "working" => usize::from(
                !self.pending.is_empty()
                    || (self.read_version != self.version
                        && self.integrated != self.version
                        && (self.members.len() > 1 || self.version > 1)),
            ),
            _ => 0,
        }
    }

    pub(super) fn minimum(&self, m: &Mission) -> usize {
        let p = self.plan(m);
        p.locked + p.required()
    }

    // The queue and mission commit in one SQLite transaction. claim() saves the
    // mission just before the Work changes from queued to starting; its new
    // claim already owns that exact revision, so it must not also be locked.
    pub(in crate::mission) fn reconcile(c: &Connection, m: &mut Mission) -> Result<()> {
        let Some(t) = m.team.as_mut().filter(|t| t.v2) else {
            return Ok(());
        };
        t.locked.clear();
        if matches!(m.phase.as_str(), "cancelled" | "delivered") {
            return Ok(());
        }
        let mut q = c.prepare_cached(
            "SELECT json_extract(body,'$.rev') FROM works WHERE id=? AND status='queued'",
        )?;
        for key in t
            .members
            .iter()
            .map(|p| &p.work)
            .chain(std::iter::once(&m.reviewer))
            .filter(|id| !id.is_empty())
        {
            if let Some(rev) = q.query_row([key], |r| r.get::<_, u64>(0)).optional()?
                && !t.claims.get(key).is_some_and(|claim| claim.1 == rev)
            {
                t.locked.insert(key.clone(), rev);
            }
        }
        let t = m.team.as_ref().unwrap();
        let mut p = t.plan(m);
        // An escalation must be recordable even when no turn remains for
        // integration. Its resolution is fenced by this same validation.
        if t.stage != "escalated" {
            p.other += t.outstanding(m);
        }
        // Recording an unexpected loss must succeed even if it exposes a
        // deficit. Resumption allocates a fresh review only after validation.
        if !m.reviewer.is_empty() && !p.current && t.locked.is_empty() {
            p.current = true;
        }
        p.validate()
    }

    pub(super) fn budget(&self, m: &Mission) -> Value {
        let mut p = self.plan(m);
        p.other += self.outstanding(m);
        let (retry, ack) = self.retry_turns(m);
        p.other += retry + ack;
        let cutoff = now().saturating_sub(600_000);
        let mut recent: Vec<_> = self
            .used
            .iter()
            .copied()
            .filter(|ts| *ts > cutoff)
            .collect();
        recent.sort_unstable();
        let unlock = recent
            .len()
            .checked_sub(self.window)
            .map(|i| recent[i].saturating_add(600_000));
        let reserve = if self.v2 {
            p.reserve()
        } else {
            self.reserve(m)
        };
        let required = if self.v2 { p.required() } else { reserve };
        json!({
            "totalLimit":CAP,"regularLimit":if self.v2 {p.regular_limit()} else {REGULAR},
            "regularAssigned":p.regular,"reviewLimit":self.review_limit(),
            "reviewAssigned":p.assigned,"reviewReserve":reserve,"remainingFixes":p.fixes,
            "missingConversations":p.regular.saturating_sub(p.regular_limit()),
            "retryTurns":retry+ack,
            "usedTurns":p.used,"lockedTurns":p.locked,"requiredTurns":required,
            "availableTurns":p.limit.saturating_sub(p.used + p.locked + required),
            "missingTurns":(p.used + p.locked + required).saturating_sub(p.limit),
            "teamTurns":p.limit,"nextUnlockAt":unlock
        })
    }

    fn estimate_role(&self, m: &Mission, id: &str) -> &'static str {
        if id == m.lead {
            "lead"
        } else if id == m.reviewer {
            "review"
        } else if self.planned_stage() == "internal"
            || (self.planned_stage() != "handoff"
                && self
                    .members
                    .last()
                    .is_some_and(|p| p.work == id && p.role == "auditor"))
        {
            "audit"
        } else {
            "member"
        }
    }

    fn forecast_locked(&self, m: &Mission, f: &mut Forecast<'_>) {
        for id in self.locked.keys().filter(|id| **id != m.lead) {
            f.parallel(self.estimate_role(m, id));
        }
        if self.locked.contains_key(&m.lead) {
            f.parallel("lead");
        }
    }

    fn forecast_stage(&self, m: &Mission, f: &mut Forecast<'_>, include_trial: bool) {
        let mut n = self.outstanding(m);
        let (retry, ack) = self.retry_turns(m);
        n += ack;
        let stage = self.planned_stage();
        if retry > 0 {
            // An incoming auditor may overlap outstanding incumbent receipts.
            for id in self.unlocked_pending() {
                f.parallel(self.estimate_role(m, id));
            }
        }
        if self.incoming() && matches!(stage, "correcting" | "audit" | "decision" | "correction") {
            if stage == "correcting" {
                f.then("audit");
                n -= 1;
            }
            // A required audit can still fit even if a subsequent appointment
            // cannot. Admission to that optional trial has its own time check.
            if include_trial {
                f.then("member");
            }
            n -= 1;
        }
        for _ in 0..n + Self::peer_turn(m) {
            f.then("lead");
        }
        let p = self.plan(m);
        f.finish(p.review, p.current, p.fixes);
    }

    pub(super) fn live_budget(&self, c: &Connection, m: &Mission, at: i64) -> Result<Value> {
        let mut v = self.budget(m);
        if !self.v2 {
            return Ok(v);
        }
        let done = matches!(m.phase.as_str(), "cancelled" | "delivered");
        let mut f = self.schedule.forecast(at, &self.used, self.window);
        let mut busy = 0usize;
        let mut stmt =
            c.prepare_cached("SELECT status,json_extract(body,'$.run_ms') FROM works WHERE id=?")?;
        for key in self
            .members
            .iter()
            .map(|p| &p.work)
            .chain(std::iter::once(&m.reviewer))
            .filter(|id| !id.is_empty())
        {
            let (state, since): (String, Option<i64>) =
                stmt.query_row([key], |r| Ok((r.get(0)?, r.get(1)?)))?;
            if matches!(state.as_str(), "starting" | "running" | "stopping") {
                f.active(self.estimate_role(m, key), since.unwrap_or_default());
                busy += 1;
            }
        }
        let cap = f.lanes.len();
        let window = self.recent(at);
        let free = cap.saturating_sub(busy).min(queue::host_free(c)?);
        f.incomplete |= free < cap.saturating_sub(busy);
        v["parallelLimit"] = json!(cap);
        v["parallelUsed"] = json!(busy);
        v["parallelFree"] = json!(free);
        v["windowLimit"] = json!(self.window);
        v["windowUsed"] = json!(window);
        v["windowFree"] = json!(self.window.saturating_sub(window));
        v["deadlineAt"] = json!(self.deadline());
        v["deadlinePassed"] = json!(!done && self.expired(at));
        v["waitReason"] = json!(if done || self.locked.is_empty() {
            ""
        } else if self.expired(at) {
            "deadline"
        } else if window >= self.window {
            "window"
        } else if free == 0 {
            "parallel"
        } else {
            ""
        });
        if !done && (self.deadline().is_some() || !self.schedule.estimates_ms.is_empty()) {
            self.forecast_locked(m, &mut f);
            self.forecast_stage(m, &mut f, true);
            let warning = f.check().err().map(|e| e.to_string());
            v["forecast"] = json!({
                "at":at, "estimatesMs":self.schedule.estimates_ms,
                "finishAt":f.end(),"incomplete":f.incomplete,
                "warning":warning, "jobs":f.jobs,
                "slackMs":self.deadline().map(|d|d.saturating_sub(f.end()))
            });
        }
        Ok(v)
    }

    fn forecast_invite(&self, m: &Mission, w: &Work, p: Plan) -> Result<()> {
        if self.deadline().is_none() {
            return Ok(());
        }
        let mut f = self.schedule.forecast(now(), &self.used, self.window);
        if matches!(w.status.as_str(), "starting" | "running") {
            f.active("lead", w.run_ms);
        }
        // The incoming audit has higher dispatch priority than a queued lead.
        f.parallel("audit");
        self.forecast_locked(m, &mut f);
        f.then("member");
        f.then("lead");
        if m.peer && Self::peer_turn(m) > 0 {
            f.then("lead");
        }
        f.finish(p.review, p.current, p.fixes);
        f.check()
    }

    pub(super) fn invite_reason(&self, m: &Mission, w: &Work) -> String {
        let review_evidence = self.v2
            && w.status == "review"
            && self.obligation["stage"] == "pending"
            && self.obligation["source"] == "evidence"
            && self.obligation["leadRev"] == w.rev;
        let concurrent_lock = self.v2
            && self.obligation["source"] == "timer"
            && self.obligation["stage"] == "pending"
            && !self.incoming();
        if self.stage != "working"
            || (!self.pending.is_empty() && !concurrent_lock)
            || m.phase != "working"
            // Only the platform's already registered time lock can admit a
            // read-only auditor while the lead is waiting for a decision.
            || (!concurrent_lock && (m.needs_answer || !m.question_stop.is_null()))
            || !review_evidence
                && !matches!(
                    w.status.as_str(),
                    "queued" | "starting" | "running" | "done"
                )
        {
            return "当前阶段或未完成回合暂不允许入场".into();
        }
        if policy::count(&self.roles()) >= self.max {
            return "已到在岗人数上限".into();
        }
        if !self.v2 {
            return if self.members.len() < REGULAR
                && self.used.len()
                    + 3
                    + DEDICATED.saturating_sub(self.reviews)
                    + usize::from(w.status == "queued")
                    <= self.turns
            {
                String::new()
            } else {
                "常规名额或收尾回合不足".into()
            };
        }
        let mut p = self.plan(m);
        p.regular += 1;
        p.review = true;
        p.other += 3; // fresh audit, first assignment and A's integration
        p.validate()
            .and_then(|_| self.forecast_invite(m, w, p))
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default()
    }

    // Check an incremental dispatch before mutating the roster. Never use a
    // forecast in reconcile(): an overrun must not roll back a receipt or stop.
    fn change_forecast(&self, m: &Mission, w: &Work) -> Option<Forecast<'_>> {
        self.deadline()?;
        let mut f = self.schedule.forecast(now(), &self.used, self.window);
        if matches!(w.status.as_str(), "starting" | "running" | "stopping") {
            f.active("lead", w.run_ms);
        }
        self.forecast_locked(m, &mut f);
        Some(f)
    }

    pub(super) fn ensure_proposal(
        &self,
        m: &Mission,
        w: &Work,
        multi: bool,
        jobs: usize,
        accept: bool,
    ) -> Result<()> {
        let extra = jobs + 1 + usize::from(accept);
        if !self.v2 {
            let reserve = if multi || m.review {
                DEDICATED.saturating_sub(self.reviews)
            } else {
                0
            };
            ensure!(
                self.used.len() + extra + reserve <= self.turns,
                "缺少接岗、复验或收尾回合"
            );
            return Ok(());
        }
        let mut p = self.plan(m);
        p.review = multi || m.review;
        p.other += extra;
        p.validate()?;
        // Keeping the current team after an audit adds no optional work.
        // Further trials run in parallel, then A accepts and integrates.
        if (jobs > 0 || accept)
            && let Some(mut f) = self.change_forecast(m, w)
        {
            for _ in 0..jobs {
                f.parallel("member");
            }
            for _ in jobs..p.other {
                f.then("lead");
            }
            f.finish(p.review, p.current, p.fixes);
            f.check()?;
        }
        Ok(())
    }

    pub(super) fn can_correct(&self, m: &Mission) -> Result<()> {
        ensure!(m.fixes < m.limit, "没有剩余纠偏次数");
        if !self.v2 {
            ensure!(self.room(m, 3), "没有足够的纠偏和复核预算");
            return Ok(());
        }
        let mut p = self.plan(m);
        p.fixes -= 1;
        p.review = true;
        p.other += 2 + if self.incoming() { 2 } else { 0 };
        p.validate()
    }

    pub(super) fn ensure_reread(&self, m: &Mission, w: &Work) -> Result<()> {
        if !self.v2 {
            ensure!(self.room(m, 2), "须保留接续和收尾回合");
            return Ok(());
        }
        let mut p = self.plan(m);
        p.other += self.outstanding(m) + 1;
        p.validate()?;
        if let Some(mut f) = self.change_forecast(m, w) {
            f.parallel("audit");
            self.forecast_stage(m, &mut f, false);
            f.check()?;
        }
        Ok(())
    }

    fn unlocked_pending(&self) -> impl Iterator<Item = &str> {
        self.pending
            .iter()
            .map(|&i| self.members[i].work.as_str())
            .filter(|id| !self.locked.contains_key(*id))
    }

    fn retry_turns(&self, m: &Mission) -> (usize, usize) {
        if !self.v2
            || self.stage != "blocked"
            || matches!(m.phase.as_str(), "delivered" | "cancelled")
        {
            return (0, 0);
        }
        let retries = self.unlocked_pending().count();
        let accept = usize::from(
            self.must_accept && self.ack_turn != 0 && !self.locked.contains_key(&m.lead),
        );
        (retries, accept)
    }

    pub(super) fn ensure_retry(&self, m: &Mission, w: &Work) -> Result<()> {
        if !self.v2 {
            ensure!(
                self.room(m, self.pending.len() + 1 + usize::from(self.must_accept)),
                "无可重试回合或额度不足"
            );
            return Ok(());
        }
        let (retries, ack) = self.retry_turns(m);
        let mut p = self.plan(m);
        p.other += retries + self.outstanding(m) + ack;
        p.validate()?;
        if retries + ack > 0
            && let Some(mut f) = self.change_forecast(m, w)
        {
            self.forecast_stage(m, &mut f, false);
            f.check()?;
        }
        Ok(())
    }

    pub(in crate::mission) fn ensure_follow(&self, m: &Mission, repair: bool) -> Result<()> {
        if !self.v2 {
            ensure!(
                self.room(m, 1) && (!m.review || self.reviews < DEDICATED),
                "接续后没有足够的独立验收名额或回合额度"
            );
            return Ok(());
        }
        let mut p = self.plan(m);
        p.current = false;
        p.fixes = p.fixes.saturating_sub(usize::from(repair));
        p.other += 1;
        p.validate()
    }

    pub(in crate::mission) fn ensure_extension(&self, m: &Mission, add: u64) -> Result<()> {
        if !self.v2 {
            return Ok(());
        }
        // The failed reviewer is already counted. Each extra correction
        // requires one more A turn and one fresh independent reviewer.
        let mut p = self.plan(m);
        p.fixes += add as usize;
        p.validate()?;
        if self.deadline().is_some() {
            let mut f = self.schedule.forecast(now(), &self.used, self.window);
            self.forecast_locked(m, &mut f);
            f.finish(p.review, p.current, p.fixes);
            f.check()?;
        }
        Ok(())
    }

    pub(super) fn ensure_review(&self, m: &Mission) -> Result<()> {
        ensure!(!self.blocked(), "团队未完成交接");
        if !self.v2 {
            ensure!(
                self.reviews < self.review_limit() && self.used.len() < self.turns,
                "独立终审回合已用尽"
            );
            return Ok(());
        }
        let mut p = self.plan(m);
        p.assigned += 1;
        p.current = true;
        p.other += 1;
        p.validate()
    }
}
