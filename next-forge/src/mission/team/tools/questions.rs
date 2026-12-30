//! A question may suspend a correction, but cannot discharge the audit.
//! Leave the team's obligation intact while the ordinary operator decision
//! protocol checks authority, the current copy, attachment and operation id.
use super::*;

pub(in crate::mission) fn waiting(m: &Mission, w: &Work) -> bool {
    m.team.as_ref().is_some_and(|t| {
        t.v2 && matches!(m.phase.as_str(), "working" | "blocked")
            && (m.needs_answer || !m.question_stop.is_null())
            && m.reviewer.is_empty()
            && w.id == m.lead
            && w.status == "done"
            && (t.stage == "blocked"
                || (t.pending.is_empty()
                    && matches!(
                        t.stage.as_str(),
                        "correcting" | "correction" | "decision" | "escalated"
                    )))
    })
}

// A queued answer can only be consumed by a step that actually reaches
// blocked. Do not expire it during the audit, a snapshot refresh or a trial.
pub(in crate::mission) fn may_apply(c: &Connection, m: &Mission, w: &Work) -> Result<bool> {
    let Some(t) = m.team.as_ref().filter(|t| t.v2) else {
        return Ok(true);
    };
    Ok(waiting(m, w) || (!t.blocked() && !lock::due(c, m, w)?))
}

pub(in crate::mission) fn deferred(m: &Mission, w: &Work) -> bool {
    m.team.as_ref().is_some_and(|t| t.v2)
        && m.controller_answer["teamStage"].is_string()
        && m.controller_answer["rev"] == w.rev + 1
}

pub(in crate::mission) fn resume(
    c: &Connection,
    m: &mut Mission,
    w: &Work,
    copy: &Value,
    mut decision: Value,
) -> Result<()> {
    ensure!(m.phase == "blocked" && waiting(m, w), "团队待答状态已改变");
    let repair = decision["action"] == "rework";
    ensure!(
        decision["rev"] == w.rev + 1
            && decision["digest"] == w.digest
            && !w.digest.is_empty()
            && if repair {
                !m.needs_answer && !m.question_stop.is_null() && m.fixes < m.limit
            } else {
                m.needs_answer && m.question_stop.is_null()
            },
        "决定与当前提问或施工成果不一致"
    );
    let t = m.team.as_ref().unwrap();
    let stage = t.stage.clone();
    decision["teamStage"] = json!(stage);
    decision["obligation"] = t.obligation["id"].clone();
    m.controller_answer = decision;
    m.needs_answer = false;
    m.question_stop = Value::Null;
    flow::shift(
        c,
        m,
        "working",
        "",
        json!({"event":"team.answer","stage":stage,
        "obligation":m.controller_answer["obligation"],"rev":w.rev+1}),
    )?;
    if stage == "correcting" {
        let t = m.team.as_ref().unwrap();
        ensure!(t.incoming() && w.rev == t.audit_rev + 1, "纠偏轮次已改变");
        t.ensure_follow(m, repair)?;
        flow::command(
            c,
            w,
            "follow",
            json!({"confirm":true,
            "prompt":"接续同一项纠偏。先读 forge_mission_context 中的 controllerAnswer 和原审计反例，仍由原审计者复查。"}),
            Some(copy),
        )?;
        // The unfinished answer turn must not be mistaken for a completed
        // correction. Keep the original auditor, first check and obligation.
        m.team.as_mut().unwrap().audit_rev = w.rev;
        if repair {
            m.fixes += 1;
        }
    } else if stage == "correction" {
        // Only a previously authorized local/route correction may start.
        // Power conflicts, missing evidence and stalled trials stay fenced.
        lock::correct(c, m, w)?;
    }
    Ok(())
}
