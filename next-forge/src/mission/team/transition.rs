//! Invitations buy one independent diagnosis. Resolution and authority are
//! explicit actions. No post is committed before the affected workers finish.
use super::*;
pub(super) fn tell(c: &Connection, m: &Mission, lead: &Work, msg: &str) -> Result<()> {
    if lead.status == "running"
        && !lead.turn.is_empty()
        && !c.query_row(
            "SELECT EXISTS(SELECT 1 FROM commands WHERE work=? AND rev=? AND kind='cancel')",
            params![lead.id, lead.rev],
            |r| r.get::<_, bool>(0),
        )?
    {
        flow::command(
            c,
            lead,
            "steer",
            json!({"turn":lead.turn,"prompt":msg}),
            None,
        )?;
    }
    log(c, m, "team.notice", json!({"message":msg,"rev":lead.rev}))
}

pub(super) fn invite(
    c: &Connection,
    m: &mut Mission,
    w: &Work,
    why: &str,
    auto: bool,
) -> Result<()> {
    let t = m.team.as_ref().context("仅 team 可发起入场")?;
    ensure!(t.can_invite(m, w), "{}", t.invite_reason(m, w));
    let id = agent::child(
        c,
        m,
        w,
        "builder",
        "独立审计。先读原始要求和客观事实，交初判后重读上下文，再交路线审计。不得预设岗位，不得施工。",
    )?;
    if t.v2 && w.mode == "copy" {
        let mut member = store::load(c, &id)?;
        member.path = member.dir().join("snapshot-1").display().to_string();
        store::save(c, &mut member)?;
    }
    let elapsed = if t.v2 && !auto {
        t.active_ms(c, m, now())?
    } else {
        0
    };
    let t = m.team.as_mut().unwrap();
    if t.v2 {
        if !auto {
            t.obligation = json!({"id":crate::id(),"source":"controller","at":now(),
                "timeMs":elapsed,"stage":"pending","reason":why});
        }
        t.obligation["work"] = json!(id);
        t.obligation["queuedAt"] = json!(now());
        t.obligation["epoch"] = json!(m.epoch);
        t.obligation["stage"] = json!("queued");
    }
    t.add(id.clone(), "auditor");
    let overlapping = !t.pending.is_empty();
    t.pending.insert(0, t.members.len() - 1);
    t.audit = Value::Null;
    t.correction.clear();
    t.proposal.clear();
    t.auto = auto;
    t.recheck = false;
    t.conflict = false;
    t.audit_rev = w.rev;
    if overlapping {
        // Incumbent workers keep their exact version and current claim.
        // No authority changed. The guest is read-only, with a distinct id.
        t.stage = "audit".into();
        t.last = why.into();
        t.obligation["stage"] = json!("audit");
        t.obligation["parallelReceipts"] = json!(t.pending.len() - 1);
    } else {
        t.set("audit", why);
    }
    log(
        c,
        m,
        "team.invited",
        json!({"work":id,"why":why,"automatic":auto,"leadRev":w.rev}),
    )?;
    if !auto && m.team.as_ref().unwrap().v2 && w.mode == "copy" {
        tell(
            c,
            m,
            w,
            "实际控制者已派出独立审计。请在安全步骤后停止改写，保留现场并结束本轮。平台会核对实际提交与入场快照，不能自行放行。",
        )?;
    }
    Ok(())
}

pub(in crate::mission) fn request(
    c: &Connection,
    m: &mut Mission,
    w: &Work,
    args: &Value,
) -> Result<Value> {
    ensure!(
        w.status == "running" && w.id == m.lead && args.get("roles").is_none(),
        "只能从当前工作请求核查"
    );
    let why = required(args, "reason", 2048)?;
    let evidence = required(args, "evidence", 4096)?;
    let t = m.team.as_ref().context("缺少分工")?;
    ensure!(t.read_version == t.version, "请先读取最新分工");
    let cause = format!("{why}（{evidence}）");
    if t.v2 {
        let key = hash(serde_json::to_vec(&(&m.id, w.rev, &cause))?);
        let repeated:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM mission_log WHERE mission=? AND json_extract(body,'$.event')='team.signal' AND json_extract(body,'$.data.id')=?)",params![m.id,key],|r|r.get(0))?;
        if !repeated {
            log(
                c,
                m,
                "team.signal",
                json!({"id":key,"work":w.id,"rev":w.rev,"reason":why,"evidence":evidence}),
            )?;
        }
        return Ok(json!({"recorded":true,"id":key,"duplicate":repeated,"hired":false}));
    }
    let repeated:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM mission_log WHERE mission=? AND json_extract(body,'$.event')='team.invited' AND json_extract(body,'$.data.why')=?)",params![m.id,cause],|r|r.get(0))?;
    ensure!(!repeated, "相同证据已核查过");
    invite(c, m, w, &cause, true)?;
    Ok(json!({"accepted":true,"stage":"audit","role":"auditor"}))
}

pub(super) fn again(c: &Connection, p: &mut Member, msg: &str) -> Result<()> {
    let prev = store::load(c, &p.work)?;
    // A launcher can fail before the first thread is bound. Only an unsent,
    // still unbound seat can start fresh without consuming a second identity.
    let never_started = prev.thread.is_empty()
        && !prev.sent
        && prev.turn.is_empty()
        && prev.previous.is_empty()
        && matches!(prev.status.as_str(), "failed" | "stopped")
        && c.query_row("SELECT EXISTS(SELECT 1 FROM mission_participants WHERE mission=? AND work=? AND thread IS NULL)",
            params![prev.mission,prev.id], |r| r.get::<_,bool>(0))?;
    ensure!(
        prev.duty == "builder" && (!prev.thread.is_empty() || never_started),
        "没有可核实的原线程，请核实后替换"
    );
    flow::command(
        c,
        &prev,
        "follow",
        json!({"confirm":true,"priority":1,"prompt":msg}),
        None,
    )?;
    if prev.mode == "read"
        && prev.path
            == prev
                .dir()
                .join(format!("snapshot-{}", prev.rev))
                .display()
                .to_string()
    {
        let mut next = store::load(c, &prev.id)?;
        next.path = next
            .dir()
            .join(format!("snapshot-{}", next.rev))
            .display()
            .to_string();
        store::save(c, &mut next)?;
    }
    p.receipt = Value::Null;
    p.read = false;
    p.compared = false;
    Ok(())
}

fn names(q: &Value) -> Result<Vec<String>> {
    if let Some(a) = q["roles"].as_array() {
        return a
            .iter()
            .map(|x| Ok(x.as_str().context("职责须为文本")?.to_owned()))
            .collect();
    }
    Ok(required(q, "roles", 140)?
        .split(',')
        .map(|x| x.trim().to_owned())
        .collect())
}

fn finish_handoff(c: &Connection, m: &mut Mission, w: &Work) -> Result<()> {
    if !m.team.as_ref().unwrap().must_accept {
        return commit(c, m, w);
    }
    let msg = "请读取 forge_mission_context 核实本轮交接的新分工、未决事项和下一行动。确认可以承担主控后调用 forge_team_accept，再按最新分工工作。";
    if w.status == "done" {
        flow::command(c, w, "follow", json!({"confirm":true,"prompt":msg}), None)?;
        m.team.as_mut().unwrap().ack_turn = w.rev + 1;
    } else {
        tell(c, m, w, msg)?;
    }
    Ok(())
}

pub(in crate::mission) fn ack(
    c: &Connection,
    m: &mut Mission,
    w: &Work,
    args: &Value,
) -> Result<Value> {
    let t = m.team.as_ref().context("缺少分工")?;
    ensure!(
        w.id == m.lead
            && w.status == "running"
            && m.phase == "working"
            && t.stage == "handoff"
            && t.grant_epoch == m.epoch
            && t.must_accept
            && t.pending.is_empty()
            && t.read_version == t.version,
        "A 须在当前授权下核对完整交接后接权"
    );
    let why = required(args, "reason", 4096)?;
    let next = required(args, "nextAction", 4096)?;
    log(
        c,
        m,
        "team.accept",
        json!({"version":t.version,"reason":why,"nextAction":next,"work":w.id,"thread":w.thread,"turn":w.turn}),
    )?;
    m.team.as_mut().unwrap().must_accept = false;
    commit(c, m, w)?;
    Ok(json!({"recorded":true,"controller":"A"}))
}
fn commit(c: &Connection, m: &mut Mission, w: &Work) -> Result<()> {
    let at = now();
    let t = m.team.as_ref().unwrap();
    ensure!(
        t.grant_epoch == m.epoch && !t.must_accept && t.stage == "handoff" && t.pending.is_empty(),
        "交接已失效或尚未完成"
    );
    let before = t.roles();
    let after = t.proposal.clone();
    let elapsed = t.active_ms(c, m, at)?;
    let incoming = t.incoming();
    if t.v2 && !incoming && elapsed >= t.notified + t.threshold() {
        lock::register(c, m, w, at, elapsed)?;
    }
    let t = m.team.as_ref().unwrap();
    let ids: Vec<_> = t
        .members
        .iter()
        .zip(&after)
        .filter(|(_, r)| r.as_str() != "retired")
        .map(|(p, _)| p.work.clone())
        .collect();
    let baseline = t.elapsed(c, m, &ids, at)?;
    let t = m.team.as_mut().unwrap();
    let prev = t.replacing_from.unwrap_or_else(|| policy::count(&before));
    let next = policy::count(&after);
    let vacant = t.replacing_from.is_some() && !incoming;
    let continuing = vacant || next == prev;
    if !vacant {
        t.replacing_from = None;
    }
    if !continuing {
        t.tier += 1;
    }
    if t.v2 && incoming && t.obligation.is_object() {
        t.obligation["stage"] = json!("resolved");
        t.obligation["resolvedAt"] = json!(at);
        if elapsed >= t.notified + t.threshold() {
            t.obligation["coveredThroughMs"] = json!(elapsed / t.threshold() * t.threshold());
        }
    }
    for (p, role) in t.members.iter_mut().zip(&after) {
        if role == "retired" {
            p.receipt = Value::Null;
        }
        p.role = role.clone();
    }
    if next > 1 {
        m.review = true;
        t.former_controller = None;
    }
    t.baseline = baseline;
    t.carried = if continuing { elapsed } else { 0 };
    t.notified = if continuing && t.v2 && !incoming {
        t.notified
    } else if continuing {
        elapsed / t.threshold() * t.threshold()
    } else {
        0
    };
    t.pending.clear();
    t.proposal.clear();
    t.conflict = false;
    t.auto = false;
    t.retry_stage.clear();
    t.alert = false;
    t.set("working", "分工已生效，A 须核对本版最新职责与工作回执");
    let version = t.version;
    let pending = t.v2 && t.obligation["stage"] == "pending";
    log(
        c,
        m,
        "team.committed",
        json!({"version":version,"before":before,"after":after,"effectiveMs":elapsed,
        "retainedTier":continuing,"vacancy":vacant}),
    )?;
    if pending {
        lock::advance(c, m, w)?;
        return Ok(());
    }
    tell(
        c,
        m,
        w,
        "Forge 当前分工及交接已更新。请立即读 forge_mission_context，核对主控、验收和需要集成的材料，以新分工为准。",
    )
}

fn propose(
    c: &Connection,
    m: &mut Mission,
    w: &Work,
    new: Vec<String>,
    authority: bool,
    why: &str,
) -> Result<()> {
    let t = m.team.as_ref().context("缺少分工")?;
    let incoming = t.incoming();
    let old = t.roles();
    ensure!(
        (incoming
            && t.stage == "decision"
            && t.audit["outcome"] == "clear"
            && t.audit_rev == w.rev)
            || (!incoming && t.stage == "working"),
        "分工变更须先通过本版独立审计"
    );
    if incoming && t.v2 && w.mode == "copy" {
        ensure!(
            lock::correctable(t, w) && !w.digest.is_empty() && t.audit["snapshot"] == w.digest,
            "尚未取得当前提交的同版审计，不能定岗或退出"
        );
    }
    ensure!(!t.conflict || authority, "冲突裁定须显式授权");
    policy::validate(&old, &new, incoming, t.max, authority)?;
    let renew = t.former_controller.is_some() && policy::count(&new) > 1;
    ensure!(
        !renew || authority,
        "上一次内部主控已于封存时卸任，再组队须由实际控制者明确授权"
    );
    let return_to_a = (policy::leader(&old) != 0 || renew) && policy::leader(&new) == 0;
    let jobs: Vec<_> = new
        .iter()
        .enumerate()
        .skip(1)
        .filter(|(i, r)| r.as_str() != "retired" && t.members[*i].role != **r)
        .map(|(i, _)| i)
        .collect();
    if let Err(err) = t.ensure_proposal(m, w, policy::count(&new) > 1, jobs.len(), return_to_a) {
        if !(t.v2 && incoming && t.auto && !jobs.is_empty() && !authority) {
            return Err(err);
        }
        let reason = format!("审计已完成，试岗超出预算，保留原班。{err}");
        let mut retained = old;
        retained.push("retired".into());
        let t = m.team.as_mut().unwrap();
        t.obligation["allocation"]["roles"] = json!(retained);
        t.obligation["allocation"]["selected"] = json!("wait");
        t.obligation["allocation"]["reason"] = json!(reason);
        return propose(c, m, w, retained, false, &reason);
    }
    let t = m.team.as_mut().unwrap();
    t.proposal = new.clone();
    t.pending = jobs;
    t.grant_epoch = m.epoch;
    t.must_accept = return_to_a;
    t.ack_turn = 0;
    t.set("handoff", why);
    for &i in &t.pending {
        again(
            c,
            &mut t.members[i],
            "分工调整。先读 forge_mission_context，核对新职责，在原授权内完成首项工作并提交对应回执。交接确认前不行使新调度权。",
        )?;
    }
    let immediate = t.pending.is_empty();
    log(
        c,
        m,
        "team.proposed",
        json!({"roles":new,"why":why,"authority":authority}),
    )?;
    if immediate {
        finish_handoff(c, m, w)?;
    }
    Ok(())
}

pub(in crate::mission) fn change(
    c: &Connection,
    m: &mut Mission,
    w: &Work,
    q: &Value,
) -> Result<()> {
    let decision = required(q, "decision", 32)?;
    let why = required(q, "reason", 4096)?;
    let authority = flag(q, "authority", false)?;
    let t = m.team.as_ref().context("仅 team 支持此操作")?;
    ensure!(
        !t.v2 || !lock::due(c, m, w)?,
        "独立检查已到期，不能由岗位调整或暂缓跳过"
    );
    ensure!(
        q["teamVersion"] == t.version
            && m.phase == "working"
            && !m.needs_answer
            && m.question_stop.is_null()
            && (lock::correctable(t, w)
                || matches!(
                    w.status.as_str(),
                    "queued" | "starting" | "running" | "done"
                )),
        "分工、委托阶段或施工状态已变化"
    );
    ensure!(
        decision == "retry" || t.pending.is_empty(),
        "已有未完成的参与者回合"
    );
    match decision.as_str() {
        "invite" => {
            ensure!(q.get("roles").is_none(), "审计前不能预定岗位");
            invite(c, m, w, &why, false)?;
        }
        "hold" if t.stage == "working" => {
            let elapsed = t.active_ms(c, m, now())?;
            let t = m.team.as_mut().unwrap();
            ensure!(
                !t.v2 || elapsed < t.notified + t.threshold(),
                "时间锁到期，不能暂缓"
            );
            t.notified = elapsed / t.threshold() * t.threshold();
            t.alert = false;
            t.last = why.clone();
            t.version += 1;
            // Holding an unchanged roster never requires another integration turn.
            if t.read_version + 1 == t.version {
                t.read_version = t.version;
            }
        }
        "hold" if t.stage == "decision" => {
            let mut roles = t.roles();
            roles.push("retired".into());
            propose(c, m, w, roles, authority, &why)?;
        }
        "correct" => {
            ensure!(
                t.stage == "correction"
                    && t.incoming()
                    && t.audit_rev == w.rev
                    && t.audit.is_object()
                    && lock::correctable(t, w),
                "仅在 A 已结束原回合且有同版待纠偏事项时接续修正"
            );
            ensure!(!t.conflict || authority, "请实际控制者明确裁定争议指令");
            t.can_correct(m)?;
            if t.v2 {
                m.review = true;
            }
            let prompt = format!(
                "在原授权内只纠正已确认的问题。使用 forge_mission_context 读取审计和原始要求。保留可复现的前后对照，完成后交回独立复查。控制者说明（不扩大范围）\n{why}"
            );
            flow::command(
                c,
                w,
                "follow",
                json!({"confirm":true,"prompt":prompt}),
                None,
            )?;
            m.fixes += 1;
            let t = m.team.as_mut().unwrap();
            t.set("correcting", &why);
        }
        "resolve" if t.v2 && t.stage == "escalated" => {
            ensure!(authority && !m.needs_answer, "须由外部实际控制者核查");
            let proof = required(q, "revise", 8192)?;
            let used = t.active_ms(c, m, now())?;
            let t = m.team.as_mut().unwrap();
            t.notified = used / t.threshold() * t.threshold();
            t.obligation["stage"] = json!("resolved");
            t.obligation["proof"] = json!(proof);
            t.obligation["resolvedAt"] = json!(now());
            t.set("working", "实际控制者已复核本次独立检查");
        }
        "resolve" => {
            ensure!(
                t.stage == "correction" && t.incoming() && t.audit_rev == w.rev,
                "当前没有同版待纠偏审计"
            );
            ensure!(authority || !t.conflict, "调度冲突须由实际控制者明确裁定");
            let proof = required(q, "revise", 8192)?;
            ensure!(proof != t.correction, "请提交不同的复核证据");
            t.ensure_reread(m, w)?;
            let t = m.team.as_mut().unwrap();
            let i = t.members.len() - 1;
            again(
                c,
                &mut t.members[i],
                "保留独立初判。请重新读取原证据和纠偏材料，复查原反例后重交路线审计。不得自行接岗。",
            )?;
            t.correction = proof;
            t.pending = vec![i];
            t.audit = Value::Null;
            t.auto = false;
            t.set("audit", &why);
        }
        "assign" => {
            ensure!(t.incoming() && t.stage == "decision", "没有获准定岗的新人");
            let roles = if q.get("roles").is_some() {
                names(q)?
            } else {
                t.proposal.clone()
            };
            propose(c, m, w, roles, authority, &why)?;
        }
        "reassign" | "replace" => {
            ensure!(t.stage == "working" && !t.incoming(), "原队必须先完成交接");
            let roles = names(q)?;
            ensure!(roles != t.roles(), "分工没有变化");
            if decision == "replace" {
                ensure!(
                    roles
                        .iter()
                        .zip(&t.members)
                        .any(|(r, p)| r == "retired" && p.role != "retired"),
                    "替换先退回一个在岗席位"
                );
                if t.v2 {
                    let former = policy::count(&t.roles());
                    ensure!(
                        policy::count(&roles) + 1 == former,
                        "每次替换恰好腾出一个席位，多人退出请用重排"
                    );
                    m.team.as_mut().unwrap().replacing_from = Some(former);
                }
            }
            propose(c, m, w, roles, authority, &why)?;
            if decision == "replace" {
                invite(c, m, w, &why, false)?;
            }
        }
        "retry" => {
            ensure!(
                t.stage == "blocked" && (!t.pending.is_empty() || t.must_accept),
                "无可重试回合"
            );
            t.ensure_retry(m, w)?;
            let t = m.team.as_mut().unwrap();
            if t.retry_stage == "handoff" {
                ensure!(authority, "交接重试须重新确认授权");
                t.grant_epoch = m.epoch;
                t.ack_turn = 0;
            }
            for &i in &t.pending {
                if store::load(c, &t.members[i].work)?.status == "queued" {
                    continue;
                }
                again(
                    c,
                    &mut t.members[i],
                    "上一轮未取得有效回执。请按最新上下文复核原证据，并重交当前阶段要求的回执。",
                )?;
            }
            let prior = t.retry_stage.clone();
            if prior == "audit" {
                t.audit = Value::Null;
            }
            t.set(&prior, &why);
            if t.must_accept && t.pending.is_empty() {
                finish_handoff(c, m, w)?;
            }
        }
        _ => bail!("当前阶段不允许该团队操作"),
    }
    log(
        c,
        m,
        "team.change",
        json!({"decision":decision,"reason":why,"authority":authority,"teamVersion":q["teamVersion"]}),
    )
}

// Only a successful final reply of this exact turn can finish its assignment.
fn certified(m: &Mission, t: &Team, i: usize, job: &Work, w: &Work) -> bool {
    let value = if t.stage == "audit" && t.members[i].role == "auditor" {
        &t.audit
    } else {
        &t.members[i].receipt
    };
    job.status == "done"
        && check_claim(m, job).is_ok()
        && value["work"] == job.id
        && value["instance"] == job.instance
        && value["thread"] == job.thread
        && value["turn"] == job.turn
        && value["version"] == t.version
        && value["epoch"] == m.epoch
        && value["rev"] == job.rev
        && value["leadRev"] == w.rev
}

fn complete(c: &Connection, m: &mut Mission, w: &Work) -> Result<()> {
    let t = m.team.as_ref().unwrap();
    for &i in &t.pending {
        let job = store::load(c, &t.members[i].work)?;
        if !flow::terminal(&job) {
            return Ok(());
        }
        if !certified(m, t, i, &job, w) {
            let why = format!(
                "{} 的工作没有本轮有效回执，暂停生效。请核查后重试。",
                t.members[i].seat
            );
            let t = m.team.as_mut().unwrap();
            t.retry_stage = t.stage.clone();
            t.set("blocked", &why);
            return log(c, m, "team.blocked", json!({"work":job.id,"reason":why}));
        }
    }
    if lock::stale(c, m, w)? {
        return Ok(());
    }
    let t = m.team.as_mut().unwrap();
    if t.stage == "internal" {
        let receipt = &t.members[t.pending[0]].receipt;
        let current = w.mode != "copy"
            || (matches!(w.status.as_str(), "review" | "done")
                && !w.digest.is_empty()
                && receipt["snapshot"] == w.digest);
        let checked = current && receipt["status"] == "clear";
        t.pending.clear();
        if checked {
            t.obligation["stage"] = json!("resolved");
            t.obligation["resolvedAt"] = json!(now());
            t.set("working", "已由未参与分支的在队检查者复核");
        } else if !current {
            t.set(
                "escalated",
                "在队复核后版本已变化，缺少同版独立结论，请实际控制者核查",
            );
        } else {
            t.set("escalated", "在队复核发现风险，交由实际控制者处理");
        }
        return log(
            c,
            m,
            "team.internal_result",
            json!({"clear":checked,"sameVersion":current}),
        );
    }
    t.pending.clear();
    if t.stage == "audit" {
        let outcome = text(&t.audit, "outcome").to_owned();
        let need = text(&t.audit, "need").to_owned();
        t.conflict |= outcome == "power";
        if outcome != "clear" {
            let reason = match outcome.as_str() {
                "local" => "局部错误，仅暂停受影响分支。请修正并核对相邻入口。",
                "route" => "共同路线有误，暂停相关动作，核对反例和替代方案。",
                "power" => "冻结冲突指令，等待外部实际控制者裁定。",
                _ => "首查证据不足，补充原始事实后重审。",
            };
            t.set("correction", reason);
            if lock::correct(c, m, w)? {
                return Ok(());
            }
            return tell(c, m, w, reason);
        }
        let roles = t.roles();
        let (choice, why) = policy::allocation_need(&need, &t.audit["remaining"]);
        let proposed = policy::recommend(&roles, choice);
        let auto = t.auto
            && !t.conflict
            && (t.former_controller.is_none() || policy::count(&proposed) <= 1)
            && (matches!(choice, "build" | "inspect" | "wait") || (t.v2 && choice == "merge"))
            && policy::validate(&roles, &proposed, true, t.max, false).is_ok();
        if t.v2 && t.obligation.is_object() {
            t.obligation["allocation"] = json!({"suggested":need,"selected":choice,"reason":why,
                "automatic":auto,"roles":proposed,"remaining":t.audit["remaining"]});
        }
        t.proposal = proposed.clone();
        t.set("decision", "审计放行，等待根据剩余工作定岗");
        if auto {
            return propose(c, m, w, proposed, false, why);
        }
        return log(
            c,
            m,
            "team.decision",
            json!({"proposal":proposed,"reason":need}),
        );
    }
    if t.stage == "handoff" {
        return finish_handoff(c, m, w);
    }
    t.set("working", "开工成员已交回本职成果，等待 A 核实");
    tell(
        c,
        m,
        w,
        "Forge 初始团队已交卷，请读取最新 forge_mission_context，整合独立成果并验证。",
    )
}

fn due(c: &Connection, m: &Mission, w: &Work) -> Result<bool> {
    if m.team.as_ref().unwrap().v2 {
        return lock::due(c, m, w);
    }
    if w.status != "running" || w.turn.is_empty() || m.needs_answer || !m.question_stop.is_null() {
        return Ok(false);
    }
    let t = m.team.as_ref().unwrap();
    let at = now();
    Ok(t.active_ms(c, m, at)? >= t.notified + t.threshold() && policy::progress(c, m, w, at)?)
}
pub(in crate::mission) fn ready(c: &Connection, m: &Mission, w: &Work) -> Result<Option<bool>> {
    let Some(t) = &m.team else { return Ok(None) };
    if m.phase != "working" {
        return Ok(None);
    }
    if t.stage == "blocked" {
        return Ok(Some(false));
    }
    if t.v2 && (lock::due(c, m, w)? || lock::observe_now(c, m, w)?) {
        return Ok(Some(true));
    }
    if t.v2
        && t.auto
        && t.stage == "correction"
        && lock::correctable(t, w)
        && !t.conflict
        && matches!(text(&t.audit, "outcome"), "local" | "route")
        && !m.needs_answer
        && m.question_stop.is_null()
    {
        return Ok(Some(true));
    }
    if !t.pending.is_empty() {
        for &i in &t.pending {
            if !flow::terminal(&store::load(c, &t.members[i].work)?) {
                return Ok(Some(false));
            }
        }
        if t.v2
            && (((t.auto || w.mode == "copy") && t.stage == "audit") || t.stage == "internal")
            && !flow::terminal(w)
        {
            return Ok(Some(false));
        }
        return Ok(Some(true));
    }
    if t.stage == "correcting" || t.must_accept {
        return Ok(Some(flow::terminal(w)));
    }
    if t.stage != "working" {
        return Ok(Some(false));
    }
    if due(c, m, w)? {
        return Ok(Some(true));
    }
    Ok(None)
}
pub(in crate::mission) fn advance(c: &Connection, m: &mut Mission, w: &Work) -> Result<bool> {
    let Some(t) = &m.team else { return Ok(false) };
    if m.phase != "working" {
        return Ok(false);
    }
    if t.v2 && (lock::advance(c, m, w)? || lock::correct(c, m, w)?) {
        return Ok(true);
    }
    let t = m.team.as_ref().unwrap();
    if !t.pending.is_empty() {
        complete(c, m, w)?;
        return Ok(true);
    }
    if t.stage == "correcting" {
        ensure!(
            w.rev == t.audit_rev + 1 && w.status == "done" && !w.digest.is_empty(),
            "本轮没有有效修正成果"
        );
        let t = m.team.as_mut().unwrap();
        let i = t.members.len() - 1;
        again(
            c,
            &mut t.members[i],
            "A 已按审计意见修正。保留原初判，对新版本重读上下文，按原反例独立复查，没有一手证据不得放行。",
        )?;
        t.audit_rev = w.rev;
        t.correction = format!(
            "修正轮次 {}，成果摘要 {}。待核实的原队报告：{}",
            w.rev,
            w.digest,
            clip(&w.reply, 4096)
        );
        t.audit = Value::Null;
        t.pending = vec![i];
        if !t.v2 {
            t.auto = false;
        }
        t.set("audit", "原队已修正，等待独立复查");
        return log(
            c,
            m,
            "team.corrected",
            json!({"rev":w.rev,"digest":w.digest}),
        )
        .map(|_| true);
    }
    if t.must_accept {
        if t.ack_turn != 0 {
            let t = m.team.as_mut().unwrap();
            t.retry_stage = "handoff".into();
            t.set("blocked", "A 未交回接权确认，须重新授权后重试");
        } else {
            finish_handoff(c, m, w)?;
        }
        return Ok(true);
    }
    ensure!(t.stage == "working", "团队仍待交接或复核");
    if !t.v2 && due(c, m, w)? {
        let used = t.active_ms(c, m, now())?;
        let t = m.team.as_mut().unwrap();
        t.notified = used / t.threshold() * t.threshold();
        t.alert = true;
        tell(
            c,
            m,
            w,
            "团队已到时间锁。先判断是否只剩等待、测试或收尾。若发现明确的独立工作、反例或低估证据，请读最新上下文，必要时调用 forge_team_request。",
        )?;
        return Ok(true);
    }
    if !flow::terminal(w) {
        return Ok(true);
    }
    if w.status == "done"
        && t.read_version != t.version
        && !m.needs_answer
        && m.question_stop.is_null()
        && (t.members.len() > 1 || t.version > 1)
    {
        ensure!(
            t.integrated != t.version && t.room(m, 1),
            "A 尚未核对本版团队回执，请人工核查后接续"
        );
        let version = t.version;
        m.team.as_mut().unwrap().integrated = version;
        flow::retry(
            c,
            m,
            w,
            "成员回执或交接晚于你上次读取。请读取最新 forge_mission_context，核对职责与所有贡献，集成后重新验证。",
            false,
            None,
            Value::Null,
        )?;
        return Ok(true);
    }
    Ok(false)
}

pub(in crate::mission) fn review(c: &Connection, m: &mut Mission, w: &Work) -> Result<()> {
    let Some(t) = &m.team else { return Ok(()) };
    t.ensure_review(m)?;
    ensure!(
        t.members.len() == 1 || t.read_version == t.version,
        "封存前仍有未核实的成员回执"
    );
    let elapsed = t.active_ms(c, m, now())?;
    let same = policy::count(&t.roles()) == 1;
    let base = t.elapsed(c, m, std::slice::from_ref(&w.id), now())?;
    let t = m.team.as_mut().unwrap();
    let previous = policy::leader(&t.roles());
    if t.v2 && previous != 0 {
        t.former_controller = Some(t.members[previous].seat.clone());
    }
    t.members[0].role = "solo".into();
    for p in t.members.iter_mut().skip(1) {
        p.role = "retired".into();
    }
    t.reviews += 1;
    t.baseline = base;
    t.carried = if same { elapsed } else { 0 };
    if !same {
        t.tier += 1;
        t.notified = 0;
        t.alert = false;
    }
    t.set("working", "已固定候选，收回各分支职责，独立验收");
    t.read_version = t.version;
    log(
        c,
        m,
        "team.sealed",
        json!({"priorTierMs":elapsed,"candidate":w.candidate_seq}),
    )
}
