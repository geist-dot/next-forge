//! Read facts from the complete mission history, including retired reviewers.
//! Only timestamps and role keys outlive each decoded row.
use super::*;

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Question {
    pub request: u64,
    pub rev: u64,
    pub source: &'static str,
    pub asked_at: i64,
    pub queued_at: Option<i64>,
    pub expired_at: Option<i64>,
    pub decision_at: Option<i64>,
    pub answered_at: Option<i64>,
    #[serde(skip)]
    queued_op: String,
    pub used_early_answer: bool,
    pub after_turn_ms: Option<i64>,
    pub decision_ms: Option<i64>,
}

#[derive(Default)]
pub(super) struct Ledger {
    pub start: i64,
    pub end: i64,
    pub rows: usize,
    pub partial: bool,
    pub phases: Vec<Span>,
    pub gates: BTreeMap<String, BTreeMap<u64, i64>>,
    pub questions: Vec<Question>,
    pending: BTreeSet<u64>,
}

impl Ledger {
    fn arm(&mut self, work: &str, rev: u64, at: i64) {
        if work.is_empty() || rev == 0 {
            self.partial = true;
            return;
        }
        self.gates
            .entry(work.into())
            .or_default()
            .entry(rev)
            .or_insert(at);
    }

    fn observe(&mut self, m: &Mission, v: &Value, at: i64) {
        let d = &v["data"];
        let detail = &d["detail"];
        let rev = d["rev"].as_u64().unwrap_or_default();
        let work = text(d, "work");
        let request = d["request"].as_u64();
        match text(v, "event") {
            "created" if !m.supervision.as_ref().is_some_and(|s| s.started_full()) => {
                self.arm(&m.lead, 1, at)
            }
            "supervision.started" => {
                if d["repairPending"] == true {
                    self.pending
                        .insert(d["leadRev"].as_u64().unwrap_or_default());
                }
                // These roles follow their own Work, not the lead's revision.
                let next = self.gates.get(work).map_or(1, |a| a.len() as u64 + 1);
                self.arm(work, next, at);
            }
            "supervision.dispatched" if d["lead"] == m.lead => self.arm(&m.lead, rev, at),
            "supervision.repair_dispatched" if work == m.lead => self.arm(work, rev, at),
            "working" => {
                if let Some(r) = detail["rev"].as_u64()
                    && r > 1
                    && !self.pending.contains(&r)
                {
                    self.arm(&m.lead, r, at);
                }
            }
            "reviewing" => self.arm(text(detail, "work"), 1, at),
            "delegated" => self.arm(work, 1, at),
            "question" => self.questions.push(Question {
                source: "lead",
                request: self.questions.len() as u64 + 1,
                rev,
                asked_at: at,
                ..Default::default()
            }),
            "blocked" if detail["event"] == "review_help" => {
                self.questions.push(Question {
                    source: "review",
                    request: detail["request"].as_u64().unwrap_or_default(),
                    rev: detail["rev"].as_u64().unwrap_or_default(),
                    asked_at: at,
                    decision_at: Some(at),
                    ..Default::default()
                });
            }
            "blocked" if detail["needsAnswer"] == true => {
                if let Some(q) = self
                    .questions
                    .last_mut()
                    .filter(|q| q.answered_at.is_none())
                {
                    q.decision_at.get_or_insert(at);
                }
            }
            "answer.queued" | "answer.expired" | "answer" => {
                if let Some(q) = self
                    .questions
                    .last_mut()
                    .filter(|q| Some(q.request) == request && q.answered_at.is_none())
                {
                    let op = text(d, "op");
                    match text(v, "event") {
                        "answer.queued" => {
                            q.queued_at = Some(at);
                            q.queued_op = op.into();
                        }
                        "answer.expired" if op == q.queued_op => q.expired_at = Some(at),
                        "answer" => {
                            q.answered_at = Some(at);
                            q.used_early_answer =
                                !op.is_empty() && op == q.queued_op && q.expired_at.is_none();
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    pub fn read(c: &Connection, m: &Mission, now: i64) -> Result<Self> {
        let mut st = c.prepare("SELECT body FROM mission_log WHERE mission=? ORDER BY seq")?;
        let mut rows = st.query([&m.id])?;
        let mut l = Self::default();
        let mut block = "blocked";
        let mut last = 0;
        while let Some(row) = rows.next()? {
            let Some(v) = row
                .get_ref(0)?
                .as_str()
                .ok()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
            else {
                l.partial = true;
                continue;
            };
            let Some(at) = v["at"].as_i64().filter(|&a| a >= last && a > 0 && a <= now) else {
                l.partial = true;
                continue;
            };
            if l.rows == 0 {
                ensure!(v["event"] == "created", "缺少有效的委托起点，无法计算耗时");
                l.start = at;
            }
            l.rows += 1;
            last = at;
            l.observe(m, &v, at);
            if v["event"] == "answer" && block == "decision" {
                // The follow and scheduling records can be a few ms later.
                block = "other";
            } else if v["event"] == "blocked" || v["event"] == "verification.prepare_interrupted" {
                let detail = &v["data"]["detail"];
                block = if detail["needsAnswer"] == true
                    || matches!(
                        text(detail, "event"),
                        "review_help" | "supervision.unresolved"
                    ) {
                    "decision"
                } else {
                    "blocked"
                };
            }
            let phase = match text(&v, "phase") {
                "working" => "working",
                "reviewing" => "reviewing",
                "verifying" => "verifying",
                "paused" => "paused",
                "held" => "held",
                "waiting_peer" => "peer",
                "ready" => "ready",
                "blocked" => block,
                "delivered" | "cancelled" => {
                    l.end = at;
                    break;
                }
                _ => {
                    l.partial = true;
                    "other"
                }
            };
            if l.phases.last().is_none_or(|p| p.kind != phase) {
                if let Some(p) = l.phases.last_mut() {
                    p.end = at
                }
                l.phases.push(Span {
                    start: at,
                    end: at,
                    kind: phase,
                });
            }
        }
        ensure!(l.rows > 0, "缺少有效的委托起点，无法计算耗时");
        let terminal = matches!(m.phase.as_str(), "delivered" | "cancelled");
        l.partial |= terminal != (l.end != 0);
        if l.end == 0 {
            l.end = if terminal { last } else { now };
        }
        if let Some(p) = l.phases.last_mut() {
            p.end = l.end
        }
        for q in &mut l.questions {
            if let Some(start) = q.decision_at {
                let end = q.answered_at.unwrap_or(l.end);
                q.decision_ms = Some(
                    l.phases
                        .iter()
                        .filter(|p| p.kind == "decision")
                        .map(|p| p.overlap(start, end))
                        .sum(),
                );
            }
        }
        Ok(l)
    }
}
