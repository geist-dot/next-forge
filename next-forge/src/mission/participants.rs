//! One new Work per participation, one underlying thread per Work. The role
//! survives a replacement, but counts and history retain both conversations.
use super::*;

fn role<'a>(structure: &str, duty: &'a str) -> &'a str {
    if structure == "small" && duty == "lead" {
        "controller"
    } else {
        duty
    }
}

pub(super) fn label(structure: &str, role: &str) -> &'static str {
    match role {
        "controller" if structure == "small" => "施工（主控）",
        "controller" => "主控",
        "lead" => "施工",
        "inspector" => "监察",
        "review" => "审查（验收成品）",
        "consult" => "协查",
        _ => "未知角色",
    }
}

pub(super) fn assign(c: &Connection, m: &Mission, w: &Work) -> Result<()> {
    let Some(s) = &m.supervision else {
        return Ok(());
    };
    let job = role(&s.structure, &w.duty);
    ensure!(
        w.mission == m.id && w.rev == 1 && w.thread.is_empty() && !w.sent,
        "参与任务必须分配新对话"
    );
    c.execute(
        "INSERT INTO mission_participants(work,mission,role) VALUES(?,?,?)",
        params![w.id, m.id, job],
    )?;
    log(
        c,
        m,
        "participant.assigned",
        json!({"structure":s.structure,"work":w.id,"role":job,
        "label":label(&s.structure,job)}),
    )
}

// Called inside the same write transaction as thread.bound, before turn/start.
// A resumed member must get its own original thread. A different work, including
// one belonging to another mission or an earlier candidate, cannot claim it.
pub(crate) fn bind_thread(c: &Connection, w: &Work, thread: &str) -> Result<()> {
    if w.mission.is_empty() || !w.profile.starts_with("[NEXT-FORGE:") {
        return Ok(());
    }
    ensure!(
        !thread.trim().is_empty() && (w.thread.is_empty() || w.thread == thread),
        "参与对话的线程不匹配"
    );
    let rows = c.execute(
        "UPDATE OR IGNORE mission_participants SET thread=? WHERE work=? AND mission=?
         AND (thread=? OR (thread IS NULL AND ?=''))",
        params![thread, w.id, w.mission, thread, w.thread],
    )?;
    ensure!(rows == 1, "任务角色未登记，或对话已用于其他参与者");
    Ok(())
}

fn roster(c: &Connection, m: &Mission, s: &supervision::State) -> Result<Value> {
    let mut required = vec![("controller", s.controller.as_str())];
    if s.structure == "full" {
        required.push(("lead", m.lead.as_str()));
    }
    required.push(("inspector", &s.inspector));
    required.push((
        "review",
        if m.reviewer.is_empty() {
            &s.reserved_review
        } else {
            &m.reviewer
        },
    ));
    let mut stmt = c.prepare(
        "SELECT work,role,thread FROM mission_participants WHERE mission=? ORDER BY rowid",
    )?;
    let mut rows = stmt.query([&m.id])?;
    let mut members = Vec::new();
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let job: String = row.get(1)?;
        let thread: Option<String> = row.get(2)?;
        let w = store::available(c, &id)?;
        let current = required.iter().any(|&(role, key)| job == role && id == key)
            || (job == "consult" && id == m.consult);
        let valid = w.as_ref().is_some_and(|w| {
            w.mission == m.id
                && job == role(&s.structure, &w.duty)
                && if w.duty == "lead" {
                    w.id == m.lead
                } else {
                    w.parent == m.lead
                }
                && thread.as_deref().unwrap_or_default() == w.thread
        });
        let started = valid && thread.as_ref().is_some_and(|t| !t.is_empty());
        members.push(json!({"role":job,"label":label(&s.structure,&job),
            "work":id,"current":current,"thread":thread,"started":started,"valid":valid,
            "status":w.as_ref().map(|w|&w.status),"rev":w.as_ref().map(|w|w.rev)}));
    }
    let mut assigned = true;
    let mut covered = true;
    let mut requirements = Vec::new();
    for (job, _) in required {
        let mut count = 0;
        let mut started = 0;
        let mut has_current = false;
        let mut current_started = false;
        for p in members
            .iter()
            .filter(|p| p["role"] == job && p["valid"] == true)
        {
            count += 1;
            has_current |= p["current"] == true;
            if p["started"] == true {
                started += 1;
                current_started |= p["current"] == true;
            }
        }
        assigned &= has_current;
        covered &= current_started;
        requirements.push(json!({"role":job,"label":label(&s.structure,job),
              "minimum":1,"assigned":count,"started":started}));
    }
    Ok(
        json!({"participants":members,"roleRequirements":requirements,
         "rolesAssigned":assigned,"rolesCovered":covered}),
    )
}

pub(super) fn present(
    c: &Connection,
    m: &Mission,
    s: &supervision::State,
    v: &mut Value,
) -> Result<()> {
    if let Value::Object(fields) = roster(c, m, s)? {
        v.as_object_mut().context("任务视图缺失")?.extend(fields);
    }
    Ok(())
}

pub(super) fn require_coverage(c: &Connection, m: &Mission) -> Result<()> {
    if let Some(s) = &m.supervision {
        ensure!(
            !m.reviewer.is_empty() && roster(c, m, s)?["rolesCovered"] == true,
            "本次任务的策略要求每个必需角色至少有一名参与者，当前独立对话记录不完整"
        );
    }
    Ok(())
}
