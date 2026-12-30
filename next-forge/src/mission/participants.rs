//! One new Work per participation, one underlying thread per Work. The role
//! survives a replacement, but counts and history retain both conversations.
use super::*;

fn role<'a>(s: &supervision::State, duty: &'a str) -> &'a str {
    if !s.dynamic() && s.structure == "small" && duty == "lead" {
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
        "builder" => "协作施工",
        "inspector" => "监察",
        "review" => "审查（验收成品）",
        "consult" => "协查",
        _ => "未知角色",
    }
}

pub(super) fn assign(c: &Connection, m: &Mission, w: &Work) -> Result<()> {
    if m.team.is_some() {
        ensure!(
            w.mission == m.id && w.rev == 1 && w.thread.is_empty() && !w.sent && team::marked(w),
            "组队必须登记全新对话"
        );
        let duty = if w.duty == "builder" {
            "member"
        } else {
            &w.duty
        };
        c.execute(
            "INSERT INTO mission_participants(work,mission,role) VALUES(?,?,?)",
            params![w.id, m.id, duty],
        )?;
        return log(
            c,
            m,
            "participant.assigned",
            json!({"structure":"team","work":w.id,"role":duty}),
        );
    }
    let Some(s) = &m.supervision else {
        return Ok(());
    };
    let job = role(s, &w.duty);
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
    let mut required = Vec::new();
    if !s.builder.is_empty() {
        required.push(("builder", s.builder.as_str()));
    } else if !s.dynamic() || s.structure == "full" {
        required.push(("controller", s.controller.as_str()));
    }
    if s.dynamic() || s.structure == "full" {
        required.push(("lead", m.lead.as_str()));
    }
    if s.structure != "micro" {
        required.push(("inspector", &s.inspector));
    }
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
                && job == role(s, &w.duty)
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
    if let Some(t) = &m.team {
        let lead = registered(c, m, &m.lead, "lead")?;
        ensure!(
            t.members
                .first()
                .is_some_and(|p| p.work == lead.id && p.seat == "A"),
            "团队集成人登记与当前工作不一致"
        );
        if m.review {
            ensure!(
                !m.reviewer.is_empty()
                    && (1..=t.review_limit()).contains(&t.reviews)
                    && !t.members.iter().any(|p| p.work == m.reviewer),
                "缺少本版独立审查对话"
            );
            let reviewer = registered(c, m, &m.reviewer, "review")?;
            ensure!(
                reviewer.parent == lead.id
                    && reviewer.thread != lead.thread
                    && reviewer.rev == 1
                    && reviewer.status == "done"
                    && !reviewer.writable(),
                "本版独立审查的关联、线程或完成状态不匹配"
            );
            // A prior version's reviewer also has a valid registration. Tie
            // this one to the current seal, including on post-release pickup.
            let reported:bool=c.query_row(
                "SELECT EXISTS(SELECT 1 FROM mission_log WHERE mission=? AND CASE WHEN json_valid(body)
                 THEN json_extract(body,'$.event')='review_report'
                  AND json_extract(body,'$.data.work')=? AND json_extract(body,'$.data.seq')=? END)",
                params![m.id,reviewer.id,lead.candidate_seq],|r|r.get(0))?;
            ensure!(
                lead.candidate_seq > 0 && reported,
                "独立审查未绑定本次封存版本"
            );
        } else {
            ensure!(
                m.reviewer.is_empty() && t.reviews == 0,
                "不能将独立终审降为自验"
            );
        }
    }
    if let Some(s) = &m.supervision {
        ensure!(
            !m.reviewer.is_empty() && roster(c, m, s)?["rolesCovered"] == true,
            "本次任务的策略要求每个必需角色至少有一名参与者，当前独立对话记录不完整"
        );
    }
    Ok(())
}

fn registered(c: &Connection, m: &Mission, id: &str, duty: &str) -> Result<Work> {
    let w = store::load(c, id)?;
    let matches: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM mission_participants
        WHERE work=? AND mission=? AND role=? AND thread=?)",
        params![w.id, m.id, duty, w.thread],
        |r| r.get(0),
    )?;
    ensure!(
        matches
            && w.mission == m.id
            && team::marked(&w)
            && w.duty == duty
            && !w.thread.trim().is_empty()
            && !w.turn.trim().is_empty(),
        "当前团队的集成或审查对话未登记，或线程已变更"
    );
    Ok(w)
}

/// Idle-exit check only. The normal dispatcher remains the sole admission
/// path and will enforce the actual window, capacity and permissions again.
pub(crate) fn team_window_waiting(c: &Connection) -> Result<bool> {
    if store::paused(c)? {
        return Ok(false);
    }
    let at = now();
    let mut stmt = c.prepare_cached(
        "SELECT w.id,w.status,w.body FROM works w
         JOIN mission_participants p ON p.work=w.id
         JOIN missions m ON m.id=p.mission
         WHERE w.status='queued' AND m.phase IN ('working','reviewing')",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let Some(w) = store::work_record(row)? else {
            continue;
        };
        if w.schedule.held || !team::marked(&w) {
            continue;
        }
        let Some(m) = scheduling_mission(c, &w.mission)? else {
            continue;
        };
        let Some(t) = m
            .team
            .as_ref()
            .filter(|t| t.stage != "blocked" && t.waiting_for_window(at))
        else {
            continue;
        };
        // Check the same role/phase gate that would apply at launch. This
        // in-memory view is never persisted and cannot consume a turn.
        let next = Work {
            status: "starting".into(),
            ..w
        };
        if team::Queue::from_team(t).active(&next, &m.phase, &m.lead, &m.reviewer) {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod team_tests {
    use super::*;

    fn put(c: &Connection, w: &Work) -> Result<()> {
        c.execute(
            "INSERT OR REPLACE INTO works(id,status,body) VALUES(?,?,?)",
            params![w.id, w.status, serde_json::to_string(w)?],
        )?;
        Ok(())
    }

    fn fixture() -> Result<(Connection, Mission, Work, Work)> {
        let c = Connection::open_in_memory()?;
        c.execute_batch(
            "CREATE TABLE works(id TEXT PRIMARY KEY,status TEXT,body TEXT);
             CREATE TABLE missions(id TEXT PRIMARY KEY,phase TEXT,body TEXT);
             CREATE TABLE mission_log(seq INTEGER PRIMARY KEY,mission TEXT,body TEXT);
             CREATE TABLE mission_participants(work TEXT PRIMARY KEY,mission TEXT,role TEXT,thread TEXT UNIQUE);
             CREATE TABLE settings(paused INTEGER);
             INSERT INTO settings VALUES(0);")?;
        let mut m = Mission {
            id: "m".into(),
            lead: "a".into(),
            phase: "ready".into(),
            reviewer: "r".into(),
            review: true,
            ..Default::default()
        };
        let version = driver::goal::Version::select(Some("goal".into()))?;
        let mut t = team::configure(
            &m,
            &json!({"windowTurns":1,"teamTurns":4}),
            "example",
            &version,
        )?;
        t.members.push(team::Member {
            seat: "A".into(),
            work: m.lead.clone(),
            role: "solo".into(),
            ..Default::default()
        });
        t.reviews = 1;
        m.team = Some(t);
        let mut a = Work {
            id: m.lead.clone(),
            duty: "lead".into(),
            mission: m.id.clone(),
            rev: 1,
            profile: "[NEXT-FORGE:team:lead]\nsource".into(),
            status: "review".into(),
            candidate_seq: 42,
            ..Default::default()
        };
        let mut r = Work {
            id: m.reviewer.clone(),
            parent: a.id.clone(),
            duty: "review".into(),
            mission: m.id.clone(),
            rev: 1,
            profile: "[NEXT-FORGE:team:review]\nreview".into(),
            status: "done".into(),
            ..Default::default()
        };
        for w in [&mut a, &mut r] {
            assign(&c, &m, w)?;
            let thread = format!("thread-{}", w.id);
            bind_thread(&c, w, &thread)?;
            w.thread = thread;
            w.turn = format!("turn-{}", w.id);
            put(&c, w)?;
        }
        log(
            &c,
            &m,
            "review_report",
            json!({"work":r.id,"seq":a.candidate_seq}),
        )?;
        Ok((c, m, a, r))
    }

    #[test]
    fn approval_and_pickup_require_the_current_seal_and_distinct_registered_threads() -> Result<()>
    {
        let (c, mut m, mut a, mut r) = fixture()?;
        require_coverage(&c, &m)?;
        m.phase = "delivered".into();
        require_coverage(&c, &m)?;
        a.candidate_seq += 1;
        put(&c, &a)?;
        assert!(require_coverage(&c, &m).is_err());
        a.candidate_seq -= 1;
        put(&c, &a)?;
        r.thread = a.thread.clone();
        put(&c, &r)?;
        assert!(require_coverage(&c, &m).is_err());
        r.thread = "thread-r".into();
        put(&c, &r)?;
        c.execute("DELETE FROM mission_participants WHERE work='r'", [])?;
        assert!(require_coverage(&c, &m).is_err());
        m.review = false;
        assert!(require_coverage(&c, &m).is_err());
        m.reviewer.clear();
        m.team.as_mut().unwrap().reviews = 0;
        require_coverage(&c, &m)?;
        c.execute("DELETE FROM mission_participants WHERE work='a'", [])?;
        assert!(require_coverage(&c, &m).is_err());
        Ok(())
    }

    #[test]
    fn temporary_window_wait_keeps_eligible_builders_and_reviewers_alive_only() -> Result<()> {
        let (c, mut m, mut a, mut r) = fixture()?;
        let persist = |m: &Mission, used: Value| -> Result<()> {
            let mut v = serde_json::to_value(m)?;
            v["team"]["used"] = used;
            c.execute(
                "INSERT OR REPLACE INTO missions VALUES(?,?,?)",
                params![m.id, m.phase, v.to_string()],
            )?;
            Ok(())
        };
        m.phase = "working".into();
        a.status = "queued".into();
        put(&c, &a)?;
        let stamp = now();
        persist(&m, json!([stamp]))?;
        assert!(team_window_waiting(&c)?);
        c.execute("UPDATE settings SET paused=1", [])?;
        assert!(!team_window_waiting(&c)?);
        c.execute("UPDATE settings SET paused=0", [])?;
        persist(&m, json!([stamp - 600_000]))?;
        assert!(!team_window_waiting(&c)?);
        persist(&m, json!([stamp, stamp, stamp, stamp]))?;
        assert!(!team_window_waiting(&c)?);
        m.phase = "paused".into();
        persist(&m, json!([stamp]))?;
        assert!(!team_window_waiting(&c)?);
        m.phase = "reviewing".into();
        persist(&m, json!([stamp]))?;
        assert!(!team_window_waiting(&c)?);
        r.status = "queued".into();
        put(&c, &r)?;
        assert!(team_window_waiting(&c)?);
        r.schedule.held = true;
        put(&c, &r)?;
        assert!(!team_window_waiting(&c)?);
        Ok(())
    }
}
