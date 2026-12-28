//! Dispatch intent survives a crash even if turn/start never reached the core.
//! Keep it intact. Only a bound turn or a local finding establishes execution.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Execution {
    Unconfirmed,
    NotStarted,
    Started,
}

pub(crate) fn execution(c: &Connection, w: &Work) -> Result<Option<Execution>> {
    if w.duty != "lead"
        || w.mission.is_empty()
        || !matches!(w.status.as_str(), "failed" | "stopped" | "unknown")
    {
        return Ok(None);
    }
    // Both turn.accepted and turn.recovered bind w.turn atomically. Neither
    // guarantees completion, so even a bound unknown still requires resolve.
    if !w.turn.is_empty() {
        return Ok(Some(Execution::Started));
    }
    if !w.sent && w.status != "unknown" {
        return Ok(Some(Execution::NotStarted));
    }
    let finding: Option<String> = c
        .query_row(
            "SELECT json_extract(body,'$.execution') FROM events
         WHERE work=? AND rev=? AND kind='work.checked' ORDER BY seq DESC LIMIT 1",
            params![w.id, w.rev],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    Ok(Some(match finding.as_deref() {
        Some("not_started") => Execution::NotStarted,
        Some("started") => Execution::Started,
        // Includes older stopped work with only a free-text reconciliation.
        _ => Execution::Unconfirmed,
    }))
}

pub(crate) fn needs_check(c: &Connection, w: &Work) -> Result<bool> {
    Ok(w.status == "unknown" || execution(c, w)? == Some(Execution::Unconfirmed))
}

impl Execution {
    pub(super) fn reason(self) -> &'static str {
        match self {
            Self::Unconfirmed => "负责人是否开工尚未确认，请先在本机核查。",
            Self::NotStarted => {
                "已核查负责人本轮未开工。请核对开工前的成果和当前附件，再决定是否退修。"
            }
            Self::Started => "负责人本轮已开工并停止。请核对本轮成果，再决定是否退修。",
        }
    }
}

// Called only by the local Work resolve transaction. Do not infer a decision
// from a missing acknowledgement, a free-text reason or the recovery scan.
pub(crate) fn confirm(c: &Connection, w: &Work, q: &Value) -> Result<Execution> {
    ensure!(q.get("token").is_none(), "仅本机可核查施工轮次");
    let actual = execution(c, w)?.context("负责人轮次不符")?;
    let outcome = match q.get("execution") {
        None if actual == Execution::Started => Execution::Started,
        Some(v) if v == "started" => Execution::Started,
        Some(v) if v == "not_started" => Execution::NotStarted,
        _ => bail!("请本机核实是否开工。无法确认请保持停止"),
    };
    ensure!(
        actual == Execution::Unconfirmed || actual == outcome,
        "核查结论与本轮开工凭证不符"
    );
    let mut m = load(c, &w.mission)?;
    ensure!(m.lead == w.id, "负责人已变化");
    ensure!(
        q.get("epoch").is_none() || q["epoch"] == m.epoch,
        "决定版已变化，请重新核查"
    );
    m.epoch += 1;
    if !m.needs_answer
        && m.question_stop.is_null()
        && (m.phase == "blocked" || (m.phase == "paused" && m.parked == "blocked"))
    {
        m.reason = outcome.reason().into();
    }
    log(
        c,
        &m,
        "execution_checked",
        json!({"work":w.id,"rev":w.rev,"execution":outcome}),
    )?;
    save(c, &mut m)?;
    Ok(outcome)
}
